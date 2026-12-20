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
use std::ffi::{CStr, CString};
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

use crate::error::{Error, ErrorKind};
use crate::factory::plugin_factory::PluginFactory;
use crate::factory::preset_discovery::PresetDiscoveryFactory;
use crate::plugin::RawInterface;
use crate::search::{Os, join_in, stem_in};
use crate::version::Version;

/// The slot of each library path ever opened. The table's lock is held only to find or make a slot; a
/// plugin's `init` and `deinit` run under the slot's own lock, so one library's entry points never block
/// another's. A slot leaves the table when its last `Entry` has run `deinit`.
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
    Error::with_source(kind, "open the library", reason, source)
}

/// The file the OS loader opens for a plugin path (`entry.h:93`: "the path to the DSO (Linux, Windows), or the
/// bundle (macOS)"): [`module_file_for`] for [`Os::current`].
///
/// A macOS `.clap` directory is a bundle: its binary is in `Contents/MacOS`, named by the `CFBundleExecutable`
/// of its `Contents/Info.plist`, so on macOS this **reads that file**. A path that is not a directory, and a
/// path on any other OS, is the library itself. A fingerprint of a plugin stats this file, the one
/// [`Entry::open`] loads.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// // A path that is not a bundle directory is the library.
/// let file = Path::new("/no/such/dir/example.clap");
/// assert_eq!(tutti_clap::entry::module_file(file), file);
/// ```
#[must_use]
pub fn module_file(path: &Path) -> PathBuf {
    if Os::current() == Os::MacOs && path.is_dir() {
        let named = std::fs::read_to_string(path.join("Contents").join("Info.plist"))
            .ok()
            .and_then(|plist| bundle_executable(&plist));
        module_file_for(Os::MacOs, path, named.as_deref())
    } else {
        path.to_path_buf()
    }
}

/// [`module_file`] for `os`, from explicit values: a pure function, so every OS's table is testable on any
/// host.
///
/// On [`Os::MacOs`] `path` is a bundle directory and the answer is `Contents/MacOS/<executable>`, where
/// `executable` is the bundle's `CFBundleExecutable`, or the bundle's stem when it is `None` (a missing or
/// binary `Info.plist`, or one that names none). Elsewhere the path is the library and is returned as it is.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use tutti_clap::entry::module_file_for;
/// use tutti_clap::search::Os;
///
/// let bundle = Path::new("/Library/Audio/Plug-Ins/CLAP/Synth.clap");
/// assert_eq!(
///     module_file_for(Os::MacOs, bundle, Some("SynthBinary")),
///     Path::new("/Library/Audio/Plug-Ins/CLAP/Synth.clap/Contents/MacOS/SynthBinary"),
/// );
/// assert_eq!(
///     module_file_for(Os::MacOs, bundle, None),
///     Path::new("/Library/Audio/Plug-Ins/CLAP/Synth.clap/Contents/MacOS/Synth"),
/// );
/// assert_eq!(module_file_for(Os::Linux, bundle, Some("x")), bundle);
/// ```
#[must_use]
pub fn module_file_for(os: Os, path: &Path, executable: Option<&str>) -> PathBuf {
    if os != Os::MacOs {
        return path.to_path_buf();
    }
    let stem = stem_in(os, path);
    match executable.or(stem.as_deref()) {
        Some(name) => join_in(os, path, &["Contents", "MacOS", name]),
        None => path.to_path_buf(),
    }
}

/// The `CFBundleExecutable` string of an XML `Info.plist`: the `<string>` that follows that `<key>`. `None`
/// for a plist that has none (or is not XML), and for a name that is empty or holds a path separator, which
/// cannot name a file of `Contents/MacOS`.
fn bundle_executable(plist: &str) -> Option<String> {
    let after_key = plist.split_once("<key>CFBundleExecutable</key>")?.1;
    let value = after_key
        .split_once("<string>")?
        .1
        .split_once("</string>")?
        .0;
    let name = value
        .trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    (!name.is_empty() && !name.contains(['/', '\\', '\0'])).then_some(name)
}

/// Drops `path`'s slot from `table` once `slot` (the last `Entry`'s handle) and the table are its only
/// holders. A caller that opens the path takes its handle under the table's lock, so a count of two is exact:
/// nobody else holds the slot or can get it.
fn release_slot(
    table: &Mutex<BTreeMap<PathBuf, Arc<PathSlot>>>,
    path: &Path,
    slot: &Arc<PathSlot>,
) {
    let mut table = table.lock();
    if Arc::strong_count(slot) == 2 && table.get(path).is_some_and(|held| Arc::ptr_eq(held, slot)) {
        table.remove(path);
    }
}

impl Entry {
    /// Loads the library at `path` and initializes it, or shares the entry already loaded from the same
    /// file.
    ///
    /// The plugin's `init` receives `path` as given, made absolute (`std::path::absolute`: a symlink is not
    /// followed and Windows gets no `\\?\` prefix); [`Entry::path`] is the canonical path the entry is shared by.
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
        // The path as given, made absolute, is what the plugin's `init` and the loader see: a canonical path
        // on Windows is a `\\?\` verbatim path, which plugins do not expect. The canonical path is the
        // slot's identity only.
        let given = std::path::absolute(path.as_ref())
            .map_err(|e| io_error(ErrorKind::Io, "the library path cannot be made absolute", e))?;
        let path = std::fs::canonicalize(&given)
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
        let c_path = given
            .to_str()
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidInput,
                    "open the library",
                    "the library path is not UTF-8",
                )
            })
            .and_then(|s| {
                CString::new(s).map_err(|e| {
                    io_error(ErrorKind::InvalidInput, "the library path holds a NUL", e)
                })
            })?;
        let file = module_file(&given);
        // SAFETY: loading a library runs its initializers, which a plugin library is trusted to make
        // safe, as the module docs state.
        let library = unsafe { Library::new(&file) }
            .map_err(|e| io_error(ErrorKind::Io, "the library could not be loaded", e))?;
        // SAFETY: `clap_entry` is a static `clap_plugin_entry`, so the symbol's address is the struct.
        let entry = unsafe { library.get::<*const clap_plugin_entry>(b"clap_entry\0") }
            .map_err(|e| io_error(ErrorKind::NotFound, "the library has no clap_entry", e))
            .and_then(|symbol| {
                NonNull::new((*symbol).cast_mut()).ok_or_else(|| {
                    Error::new(
                        ErrorKind::Malformed,
                        "open the library",
                        "clap_entry is null",
                    )
                })
            })?;
        // SAFETY: the entry is a live static of the loaded library.
        let raw = unsafe { *entry.as_ref() };
        let version = Version::from_raw(raw.clap_version);
        if !version.is_compatible() {
            return Err(Error::incompatible(
                "open the library",
                "the entry's clap_version is not compatible",
                version,
            ));
        }
        let (Some(init), Some(_), Some(_)) = (raw.init, raw.deinit, raw.get_factory) else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "open the library",
                "clap_entry lacks init, deinit or get_factory",
            ));
        };
        // SAFETY: the plugin's `init`, called once for this load with a NUL-terminated path.
        if !unsafe { init(c_path.as_ptr()) } {
            return Err(Error::new(
                ErrorKind::Refused,
                "open the library",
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
        Some(PluginFactory::new(self, raw.non_null().cast()))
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
        Some(PresetDiscoveryFactory::new(self, raw.non_null().cast()))
    }

    /// What `get_factory` gives for `id`, for a factory this crate does not know: the pointer to the
    /// library's factory struct, `None` when it has none. The function is safe; **using the pointer is the
    /// caller's `unsafe`**:
    ///
    /// - cast it to the C type the id names (`clap_plugin_factory` for `CLAP_PLUGIN_FACTORY_ID`, ...), and
    ///   call its functions on the thread its header allows;
    /// - the [`RawInterface`] borrows this `Entry`, and the pointer is valid while the library stays loaded,
    ///   which is while this `Entry` (or a clone, or a plugin made from it) lives: do not keep a copy of the
    ///   pointer past that.
    ///
    /// `get_factory` is `[thread-safe]`.
    #[must_use]
    pub fn raw_factory(&self, id: &CStr) -> Option<RawInterface<'_>> {
        // SAFETY: the entry is live and `get_factory` was checked present in `open`.
        let get = unsafe { self.data.entry.as_ref() }.get_factory?;
        // SAFETY: `id` is NUL-terminated; CLAP makes `get_factory` thread-safe.
        NonNull::new(unsafe { get(id.as_ptr()) }.cast_mut()).map(RawInterface::new)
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
        drop(state);
        release_slot(&TABLE, &self.data.path, &self.slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_macos_bundle_opens_its_named_executable_else_its_stem() {
        // entry.h:93: the macOS path is the bundle; its binary is `Contents/MacOS/<name>`.
        let bundle = Path::new("/Library/Audio/Plug-Ins/CLAP/Synth.clap");
        assert_eq!(
            module_file_for(Os::MacOs, bundle, Some("Other")),
            Path::new("/Library/Audio/Plug-Ins/CLAP/Synth.clap/Contents/MacOS/Other")
        );
        assert_eq!(
            module_file_for(Os::MacOs, bundle, None),
            Path::new("/Library/Audio/Plug-Ins/CLAP/Synth.clap/Contents/MacOS/Synth")
        );
    }

    #[test]
    fn linux_and_windows_open_the_path_itself() {
        // entry.h:93: "the path to the DSO (Linux, Windows)".
        let file = Path::new("synth.clap");
        for os in [Os::Linux, Os::Windows] {
            assert_eq!(module_file_for(os, file, Some("x")), file, "{os:?}");
        }
    }

    #[test]
    fn a_path_that_is_not_a_directory_is_its_own_module_file() {
        let file = Path::new("/no/such/file.clap");
        assert_eq!(module_file(file), file);
    }

    #[test]
    fn the_bundle_executable_is_the_string_after_its_key() {
        let plist = "<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict>\n\
            <key>CFBundleName</key>\n<string>Other</string>\n\
            <key>CFBundleExecutable</key>\n\t<string> Real &amp; Name </string>\n</dict></plist>";
        assert_eq!(bundle_executable(plist).as_deref(), Some("Real & Name"));
    }

    #[test]
    fn a_plist_without_a_usable_executable_name_gives_none() {
        for plist in [
            "<dict><key>CFBundleName</key><string>x</string></dict>",
            "<dict><key>CFBundleExecutable</key></dict>",
            "<dict><key>CFBundleExecutable</key><string></string></dict>",
            "<dict><key>CFBundleExecutable</key><string>../up</string></dict>",
            "bplist00\u{0}\u{1}",
        ] {
            assert_eq!(bundle_executable(plist), None, "{plist}");
        }
    }

    fn slot() -> Arc<PathSlot> {
        Arc::new(PathSlot {
            state: Mutex::new(SlotState {
                data: None,
                holders: 0,
            }),
        })
    }

    #[test]
    fn a_slot_leaves_the_table_only_when_the_last_holder_releases_it() {
        let table = Mutex::new(BTreeMap::new());
        let path = PathBuf::from("/a.clap");
        let last = slot();
        table.lock().insert(path.clone(), Arc::clone(&last));
        let other = Arc::clone(&last);
        release_slot(&table, &path, &last);
        assert!(
            table.lock().contains_key(&path),
            "another holder keeps the slot"
        );
        drop(other);
        release_slot(&table, &path, &last);
        assert!(table.lock().is_empty(), "the last holder drops it");
    }
}
