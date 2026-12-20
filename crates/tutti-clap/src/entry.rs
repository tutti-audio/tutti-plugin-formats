//! `clap_plugin_entry` (entry.h): a loaded `.clap` library.
//!
//! A plugin library is native code that runs when it is loaded and whenever it is called: opening one trusts
//! it to follow CLAP, as running any program does. [`Entry::open`] is safe on that understanding.
//!
//! The library is initialized once per file, however many [`Entry`] values and plugins share it: `init` runs
//! when the first is opened and `deinit` when the last `Entry` and the last plugin made from it are gone,
//! after which the library is unloaded. An [`Entry`] is `Send + Sync` and cheap to clone. On macOS the path may
//! be a `.clap` bundle directory; elsewhere it is the library file.
//!
//! From an entry the app takes [`plugin_factory`](Entry::plugin_factory) (the plugins) and
//! [`preset_discovery_factory`](Entry::preset_discovery_factory) (the presets), then creates a plugin with a
//! [`Host`](crate::host::Host): see the [crate docs](crate#quick-start) for the whole path.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Arc;

use clap_sys::entry::clap_plugin_entry;
use clap_sys::factory::plugin_factory::CLAP_PLUGIN_FACTORY_ID;
use clap_sys::factory::preset_discovery::{
    CLAP_PRESET_DISCOVERY_FACTORY_ID, CLAP_PRESET_DISCOVERY_FACTORY_ID_COMPAT,
};
use libloading::Library;
use tutti_rt_lock::Mutex;

use crate::error::{Error, ErrorKind, Operation};
use crate::factory::plugin_factory::PluginFactory;
use crate::factory::preset_discovery::PresetDiscoveryFactory;
use crate::version::Version;

/// The slot of each library path ever opened. The table's lock is held only to find or make a slot; a
/// plugin's `init` and `deinit` run under the slot's own lock, so one library's entry points never block
/// another's. A slot stays for the life of the process: it is a path and an empty lock.
static TABLE: Mutex<BTreeMap<PathBuf, Arc<PathSlot>>> = Mutex::new(BTreeMap::new());

/// One library path: `init` ran once for `data`, and runs again only after `deinit`. Its lock serialises
/// `init` and `deinit` for the path.
#[derive(Debug)]
struct PathSlot {
    state: Mutex<SlotState>,
}

#[derive(Debug)]
struct SlotState {
    data: Option<Arc<EntryData>>,
    holders: usize,
}

struct EntryData {
    path: PathBuf,
    entry: NonNull<clap_plugin_entry>,
    version: Version,
    /// Unloaded after the last `Entry` is gone and `deinit` ran: declared last, dropped last.
    _library: Library,
}

// SAFETY: `entry` points into the loaded library, which `_library` keeps loaded, and CLAP makes
// `get_factory` thread-safe; `init` and `deinit` run under the path slot's lock.
unsafe impl Send for EntryData {}
// SAFETY: as above; the struct is read-only after it is made.
unsafe impl Sync for EntryData {}

/// A loaded CLAP library. Cloning shares it; it stays loaded while a clone or a plugin made from it lives.
///
/// It is `Send + Sync`: `get_factory` is `[thread-safe]`, and `init` and `deinit` run under a lock.
///
/// CLAP asks a host to call `init` and `deinit` once each, in matched pairs: the binding keeps one entry per
/// library file (by canonical path, process-wide), calls `init` when the first `Entry` is opened and `deinit`
/// when the last `Entry` and the last plugin made from it are gone.
///
/// # Examples
///
/// ```no_run
/// use tutti_clap::entry::Entry;
///
/// let entry = Entry::open("/usr/lib/clap/example.clap")?;
/// let factory = entry.plugin_factory().expect("a plugin library has a plugin factory");
/// println!("{} plugins", factory.descriptors().len());
/// # Ok::<(), tutti_clap::Error>(())
/// ```
#[derive(Debug)]
pub struct Entry {
    data: Arc<EntryData>,
    slot: Arc<PathSlot>,
}

impl std::fmt::Debug for EntryData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EntryData")
            .field("path", &self.path)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

fn io_error(
    kind: ErrorKind,
    reason: &'static str,
    source: impl std::error::Error + Send + Sync + 'static,
) -> Error {
    Error::with_source(Operation::Open, kind, reason, source)
}

/// The file `dlopen` takes for a plugin path: a bundle directory on macOS holds its binary in
/// `Contents/MacOS`; elsewhere the path is the library.
fn library_file(path: &Path) -> PathBuf {
    if cfg!(target_os = "macos")
        && path.is_dir()
        && let Some(stem) = path.file_stem()
    {
        return path.join("Contents").join("MacOS").join(stem);
    }
    path.to_path_buf()
}

impl Entry {
    /// Loads the library at `path` and initializes it, or shares the entry already loaded from the same
    /// file.
    ///
    /// The library's `clap_version` must be compatible, and its `init` must return true. When it does not,
    /// the binding calls nothing else in the library (`deinit` included, entry.h:87-89).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the path does not exist or the library cannot be loaded,
    /// [`ErrorKind::NotFound`] when it has no `clap_entry` symbol, [`ErrorKind::Malformed`] when `clap_entry`
    /// is null or lacks `init`, `deinit` or `get_factory`, [`ErrorKind::Incompatible`] when its version is not
    /// compatible ([`Error::plugin_version`] has it), [`ErrorKind::Refused`] when `init` returns false,
    /// [`ErrorKind::InvalidInput`] when the path is not UTF-8 or holds a NUL.
    pub fn open(path: impl AsRef<Path>) -> Result<Entry, Error> {
        let path = std::fs::canonicalize(path.as_ref())
            .map_err(|e| io_error(ErrorKind::Io, "the library path cannot be resolved", e))?;
        let slot = Arc::clone(TABLE.lock().entry(path.clone()).or_insert_with(|| {
            Arc::new(PathSlot {
                state: Mutex::new(SlotState {
                    data: None,
                    holders: 0,
                }),
            })
        }));
        // From here the path's own lock is held, across `init`: a second `open` of the path waits for it
        // and then shares the result.
        let mut state = slot.state.lock();
        if let Some(data) = state.data.clone() {
            state.holders += 1;
            return Ok(Entry {
                data,
                slot: Arc::clone(&slot),
            });
        }
        let c_path = path
            .to_str()
            .ok_or_else(|| {
                Error::new(
                    Operation::Open,
                    ErrorKind::InvalidInput,
                    "the library path is not UTF-8",
                )
            })
            .and_then(|s| {
                CString::new(s).map_err(|e| {
                    io_error(ErrorKind::InvalidInput, "the library path holds a NUL", e)
                })
            })?;
        let file = library_file(&path);
        // SAFETY: loading a library runs its initializers, which a plugin library is trusted to make
        // safe, as the module docs state.
        let library = unsafe { Library::new(&file) }
            .map_err(|e| io_error(ErrorKind::Io, "the library could not be loaded", e))?;
        // SAFETY: `clap_entry` is a static `clap_plugin_entry`, so the symbol's address is the struct.
        let entry = unsafe { library.get::<*const clap_plugin_entry>(b"clap_entry\0") }
            .map_err(|e| io_error(ErrorKind::NotFound, "the library has no clap_entry", e))
            .and_then(|symbol| {
                NonNull::new((*symbol).cast_mut()).ok_or_else(|| {
                    Error::new(Operation::Open, ErrorKind::Malformed, "clap_entry is null")
                })
            })?;
        // SAFETY: the entry is a live static of the loaded library.
        let raw = unsafe { *entry.as_ref() };
        let version = Version::from_raw(raw.clap_version);
        if !version.is_compatible() {
            return Err(Error::incompatible(
                Operation::Open,
                "the entry's clap_version is not compatible",
                version,
            ));
        }
        let (Some(init), Some(_), Some(_)) = (raw.init, raw.deinit, raw.get_factory) else {
            return Err(Error::new(
                Operation::Open,
                ErrorKind::Malformed,
                "clap_entry lacks init, deinit or get_factory",
            ));
        };
        // SAFETY: the plugin's `init`, called once for this load with a NUL-terminated path.
        if !unsafe { init(c_path.as_ptr()) } {
            return Err(Error::new(
                Operation::Open,
                ErrorKind::Refused,
                "the plugin entry's init returned false",
            ));
        }
        let data = Arc::new(EntryData {
            path: path.clone(),
            entry,
            version,
            _library: library,
        });
        state.data = Some(Arc::clone(&data));
        state.holders = 1;
        drop(state);
        Ok(Entry { data, slot })
    }

    /// The path the library was opened from, resolved to its canonical form.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.data.path
    }

    /// The CLAP version the library implements.
    #[must_use]
    pub fn clap_version(&self) -> Version {
        self.data.version
    }

    /// The library's plugin factory, `None` when it has none. `get_factory` is `[thread-safe]`.
    #[must_use]
    pub fn plugin_factory(&self) -> Option<PluginFactory<'_>> {
        let raw = self.raw_factory(CLAP_PLUGIN_FACTORY_ID)?;
        Some(PluginFactory::new(self, raw.cast()))
    }

    /// The library's preset discovery factory, `None` when it has none. `get_factory` is `[thread-safe]`.
    ///
    /// Asks for `CLAP_PRESET_DISCOVERY_FACTORY_ID`, then for its `_COMPAT` id (the draft id the header says
    /// is "100% compatible").
    #[must_use]
    pub fn preset_discovery_factory(&self) -> Option<PresetDiscoveryFactory<'_>> {
        let raw = self
            .raw_factory(CLAP_PRESET_DISCOVERY_FACTORY_ID)
            .or_else(|| self.raw_factory(CLAP_PRESET_DISCOVERY_FACTORY_ID_COMPAT))?;
        Some(PresetDiscoveryFactory::new(self, raw.cast()))
    }

    /// What `get_factory` gives for `id`, for a factory this crate does not know: the pointer to the
    /// library's factory struct, `None` when it has none. The function is safe; **using the pointer is the
    /// caller's `unsafe`**:
    ///
    /// - cast it to the C type the id names (`clap_plugin_factory` for `CLAP_PLUGIN_FACTORY_ID`, ...), and
    ///   call its functions on the thread its header allows;
    /// - it is valid while the library stays loaded, which is while this `Entry` (or a clone, or a plugin made
    ///   from it) lives: do not keep it past that. The `&self` borrow does not bound it.
    ///
    /// `get_factory` is `[thread-safe]`.
    #[must_use]
    pub fn raw_factory(&self, id: &CStr) -> Option<NonNull<c_void>> {
        // SAFETY: the entry is live and `get_factory` was checked present in `open`.
        let get = unsafe { self.data.entry.as_ref() }.get_factory?;
        // SAFETY: `id` is NUL-terminated; CLAP makes `get_factory` thread-safe.
        NonNull::new(unsafe { get(id.as_ptr()) }.cast_mut())
    }
}

impl Clone for Entry {
    fn clone(&self) -> Self {
        self.slot.state.lock().holders += 1;
        Entry {
            data: Arc::clone(&self.data),
            slot: Arc::clone(&self.slot),
        }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        let mut state = self.slot.state.lock();
        state.holders -= 1;
        if state.holders > 0 {
            return;
        }
        let data = state.data.take();
        // SAFETY: the last `Entry` is gone, so no plugin made from it lives; `init` ran for this load, and
        // the slot's lock keeps another `open` of the path from running its `init` before this returns.
        if let Some(deinit) = unsafe { self.data.entry.as_ref() }.deinit {
            // SAFETY: as above.
            unsafe { deinit() };
        }
        drop(data);
    }
}
