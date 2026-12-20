//! Loading a VST 3 module: the SDK's `public.sdk/source/vst/hosting/module*.{cpp,h}`.
//!
//! [`Module::open`] loads a library (a `.vst3` bundle directory or a plain library file), runs the platform's
//! entry hook once and takes the plugin factory; [`Module::factory`] reads it. The entry hook is
//! `ModuleEntry` on Linux, `bundleEntry` on macOS (both mandatory) and `InitDll` on Windows (optional); the
//! exit hook runs once when the last holder drops. A second `open` of the same path shares the first
//! one's library and factory. Scanning for plugins is the app's: the binding names where a bundle's binary
//! lives ([`bundle::module_binary`]) and nothing else.
//!
//! **Threads.** A `Module` is `Send + Sync`: it is a holder count and a path. The entry hook runs in `open`,
//! which takes a [`MainThreadMarker`]. The SDK states no thread for the exit hook, so the binding runs it
//! on the main thread: when the last holder drops on any other thread the library stays loaded, parked on a
//! list, until the next main-thread call that holds a marker ([`Module::open`], [`Module::factory`] or the
//! drop of a `Plugin` on the main thread) finishes it.
//!
//! # Trust
//!
//! Loading a library runs its initializers, and a plugin is native code that can do anything the process
//! can: the app decides which libraries to open.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, OnceLock};

use libloading::Library;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_vst3_sys::ComWrapper;
use tutti_vst3_sys::Steinberg::IPluginFactory;

use crate::callbacks::FactoryContext;
use crate::error::{Error, ErrorKind, Operation};
use crate::factory::Factory;
use crate::parking::Lot;

/// What names one library file: its device and inode on unix (two hard links or bind mounts of one file are one
/// image to the loader, so one slot), its canonical path elsewhere.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SlotKey {
    #[cfg(unix)]
    Inode(u64, u64),
    Path(PathBuf),
}

impl SlotKey {
    fn of(path: &Path) -> SlotKey {
        #[cfg(unix)]
        if let Ok(meta) = std::fs::metadata(path) {
            use std::os::unix::fs::MetadataExt;
            return SlotKey::Inode(meta.dev(), meta.ino());
        }
        SlotKey::Path(path.to_path_buf())
    }
}

static TABLE: Mutex<BTreeMap<SlotKey, Arc<PathSlot>>> = Mutex::new(BTreeMap::new());
static PENDING: Mutex<Vec<Arc<ModuleData>>> = Mutex::new(Vec::new());
/// Held for a whole drain, so a caller that finds the list empty because another caller took it waits for that
/// caller's exit hooks to finish: the entry hook of a reopened image never runs before the exit hook of the
/// image it replaces, whichever thread the marker's holder is.
static DRAIN: Mutex<()> = Mutex::new(());

impl std::fmt::Debug for PathSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PathSlot").finish_non_exhaustive()
    }
}

struct PathSlot {
    key: SlotKey,
    state: Mutex<SlotState>,
}

struct SlotState {
    data: Option<Arc<ModuleData>>,
    holders: usize,
}

type ExitFn = unsafe extern "C" fn() -> bool;

/// The loaded library, its factory and its exit hook.
pub(crate) struct ModuleData {
    path: PathBuf,
    main: MainThreadId,
    factory: NonNull<IPluginFactory>,
    exit: Option<ExitFn>,
    context: OnceLock<ComWrapper<FactoryContext>>,
    context_given: std::sync::atomic::AtomicBool,
    library: Option<Library>,
    /// The parked-object lots of the plugins made from this module, freed after the library is unloaded.
    lots: Mutex<Vec<Arc<Lot>>>,
}

// SAFETY: `factory` is an owned reference to the plugin's factory, which VST 3 makes callable from any thread
// (a factory is thread-safe by the SDK's contract); `exit` is a function of the loaded library, which
// `library` keeps loaded; both are touched only under the slot's lock or after the last holder is gone.
unsafe impl Send for ModuleData {}
// SAFETY: as above; the struct is read-only after it is made.
unsafe impl Sync for ModuleData {}

impl std::fmt::Debug for ModuleData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleData")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl ModuleData {
    pub(crate) fn factory_ptr(&self) -> *mut IPluginFactory {
        self.factory.as_ptr()
    }

    /// The host context for `setHostContext`, the first time it is asked for; `None` after that: a module's
    /// factory is given its context once, by the first `Factory` of the module.
    pub(crate) fn host_context_once(&self) -> Option<&ComWrapper<FactoryContext>> {
        (!self
            .context_given
            .swap(true, std::sync::atomic::Ordering::AcqRel))
        .then(|| self.host_context())
    }

    pub(crate) fn host_context(&self) -> &ComWrapper<FactoryContext> {
        self.context
            .get_or_init(|| ComWrapper::new(FactoryContext::new()))
    }

    /// Takes a plugin's lot: its parked objects are freed when the module finishes.
    pub(crate) fn adopt(&self, lot: Arc<Lot>) {
        let mut lots = self.lots.lock();
        // A lot nothing else holds and nothing is parked in can never be filled again.
        lots.retain(|l| Arc::strong_count(l) > 1 || l.len() > 0);
        lots.push(lot);
    }

    /// Releases the factory, runs the exit hook and unloads: on the main thread.
    fn finish(mut self: Arc<Self>) {
        let Some(data) = Arc::get_mut(&mut self) else {
            // A `Factory` still borrows it: leave it for the next drain.
            PENDING.lock().push(self);
            return;
        };
        // SAFETY: the factory pointer is an owned reference from `GetPluginFactory`, released once.
        unsafe {
            let ptr = data.factory.as_ptr();
            ((*(*ptr).vtbl).base.release)(ptr.cast());
        }
        data.context.take();
        if let Some(exit) = data.exit {
            // SAFETY: the exit hook of the loaded library, called once after the factory is released.
            unsafe { exit() };
        }
        drop(data.library.take());
        // No plugin code is left to reach a parked object.
        for lot in data.lots.get_mut().drain(..) {
            lot.free();
        }
    }
}

/// Finishes the modules whose last holder dropped off the main thread.
pub(crate) fn drain_pending(_main: MainThreadMarker) {
    let _draining = DRAIN.lock();
    let parked = std::mem::take(&mut *PENDING.lock());
    for data in parked {
        data.finish();
    }
}

/// A loaded VST 3 module.
///
/// `Clone` adds a holder; every plugin holds one, so the library outlives its instances.
#[derive(Debug)]
pub struct Module {
    pub(crate) data: ManuallyDrop<Arc<ModuleData>>,
    slot: Arc<PathSlot>,
}

fn io_error(
    kind: ErrorKind,
    reason: &'static str,
    source: impl std::error::Error + Send + Sync + 'static,
) -> Error {
    Error::with_source(Operation::Open, kind, reason, source)
}

impl Module {
    /// Opens the module at `path`: a `.vst3` bundle directory or a library file.
    ///
    /// The entry hook (`ModuleEntry`, `bundleEntry` or `InitDll`) runs once when the first `Module` of a
    /// path opens, under that path's own lock; a second `open` of the path waits for it and shares the
    /// result. A module whose entry hook fails is unloaded.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Io`]: the path cannot be resolved or the library cannot be loaded.
    /// - [`ErrorKind::Incompatible`]: the library has no mandatory entry or exit hook, or no
    ///   `GetPluginFactory`: it is not a VST 3 module.
    /// - [`ErrorKind::Refused`]: the entry hook answered `false`.
    /// - [`ErrorKind::Malformed`]: `GetPluginFactory` answered null.
    /// - [`ErrorKind::InvalidInput`]: the path is not UTF-8 or holds a NUL.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::module::Module;
    /// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    ///
    /// let main = MainThreadMarker::new().expect("on the main thread");
    /// let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
    /// // A second open of the same file shares the first one's library and entry hook.
    /// let again = Module::open(main, module.path())?;
    /// assert_eq!(again.path(), module.path());
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn open(main: MainThreadMarker, path: impl AsRef<Path>) -> Result<Module, Error> {
        let resolve = |path: &Path| {
            std::fs::canonicalize(path)
                .map_err(|e| io_error(ErrorKind::Io, "the module path cannot be resolved", e))
        };
        let given = resolve(path.as_ref())?;
        // The slot is keyed by the library file, so a bundle's path and its binary's path share one load and
        // one entry hook.
        let path = resolve(&library_file(&given)?)?;
        let key = SlotKey::of(&path);
        let slot = Arc::clone(TABLE.lock().entry(key.clone()).or_insert_with(|| {
            Arc::new(PathSlot {
                key: key.clone(),
                state: Mutex::new(SlotState {
                    data: None,
                    holders: 0,
                }),
            })
        }));
        // From here the path's own lock is held, across the entry hook.
        let mut state = slot.state.lock();
        // After the slot's lock: a last holder that parked its image under this lock is drained here, so the
        // entry hook never runs on an image the exit hook is still to unload.
        drain_pending(main);
        if let Some(data) = state.data.clone() {
            state.holders += 1;
            return Ok(Module {
                data: ManuallyDrop::new(data),
                slot: Arc::clone(&slot),
            });
        }
        let data = match load(&given, &path, main) {
            Ok(data) => data,
            Err(error) => {
                drop(state);
                release_slot(&key, &slot);
                return Err(error);
            }
        };
        let data = Arc::new(data);
        state.data = Some(Arc::clone(&data));
        state.holders = 1;
        drop(state);
        Ok(Module {
            data: ManuallyDrop::new(data),
            slot,
        })
    }

    /// The module's canonical library file: the same for the bundle's path and its binary's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.data.path
    }

    /// The module's factory. The first `Factory` of a module calls `setHostContext` (once per module, never again) with a static
    /// context that answers `IHostApplication` only and carries no per-host state: a plugin that asks it
    /// for `IRunLoop` gets `kNoInterface` (the run loop reaches a plugin through its per-instance context).
    #[must_use]
    pub fn factory(&self, main: MainThreadMarker) -> Factory<'_> {
        drain_pending(main);
        Factory::new(self, main)
    }

    /// The module's `IPluginFactory` as an opaque pointer, for a plugin interface the binding has no safe
    /// method for. The reference is the module's: it is valid while the module lives, and the caller adds a
    /// reference of its own to keep it.
    #[must_use]
    pub fn raw_factory(&self, main: MainThreadMarker) -> NonNull<c_void> {
        drain_pending(main);
        self.data.factory.cast()
    }
}

impl Clone for Module {
    fn clone(&self) -> Self {
        self.slot.state.lock().holders += 1;
        Module {
            data: ManuallyDrop::new(Arc::clone(&self.data)),
            slot: Arc::clone(&self.slot),
        }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        let mut state = self.slot.state.lock();
        state.holders -= 1;
        if state.holders > 0 {
            // A holder that is not the last lets go of its reference under the slot's lock, so the last
            // holder's `Arc::get_mut` never sees it.
            // SAFETY: `data` is dropped once, here, and never used again.
            unsafe { ManuallyDrop::drop(&mut self.data) };
            return;
        }
        // The last holder keeps the slot's lock until the image is finished or parked: a concurrent `open`
        // of the file waits, and then finds either a loaded slot or none with nothing left to unload.
        let held = state.data.take();
        drop(held);
        // SAFETY: `data` is taken once, here, and never used again.
        let data = unsafe { ManuallyDrop::take(&mut self.data) };
        // The exit hook runs on the main thread, here or at the next main-thread call.
        if data.main.is_current() {
            data.finish();
        } else {
            PENDING.lock().push(data);
        }
        // Only now does the slot leave the table: an `open` that makes a slot of its own finds the parked
        // image in `PENDING` and finishes it before it loads.
        release_slot(&self.slot.key, &self.slot);
        drop(state);
    }
}

/// The names of the entry and exit hooks of this OS.
#[cfg(target_os = "linux")]
const HOOKS: (&[u8], &[u8], bool) = (b"ModuleEntry\0", b"ModuleExit\0", true);
#[cfg(target_os = "macos")]
const HOOKS: (&[u8], &[u8], bool) = (b"bundleEntry\0", b"bundleExit\0", true);
#[cfg(windows)]
const HOOKS: (&[u8], &[u8], bool) = (b"InitDll\0", b"ExitDll\0", false);
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
const HOOKS: (&[u8], &[u8], bool) = (b"ModuleEntry\0", b"ModuleExit\0", true);

/// The file to load for `path`: the binary of a bundle directory, else the path itself.
fn library_file(path: &Path) -> Result<PathBuf, Error> {
    if path.is_dir() {
        bundle::module_binary(path)
    } else {
        Ok(path.to_path_buf())
    }
}

#[cfg(target_os = "macos")]
mod cf {
    //! The `CFBundleRef` `bundleEntry` is given.

    use std::ffi::c_void;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: *const c_void,
            buffer: *const u8,
            len: isize,
            is_directory: u8,
        ) -> *const c_void;
        fn CFBundleCreate(allocator: *const c_void, url: *const c_void) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }

    /// An owned `CFBundleRef` of the bundle at `path` (null when it is not a bundle).
    pub(super) struct Bundle(pub(super) *const c_void);

    impl Bundle {
        pub(super) fn new(path: &Path) -> Bundle {
            let bytes = path.as_os_str().as_bytes();
            // SAFETY: the buffer is `bytes.len()` readable bytes; the URL is released below.
            let url = unsafe {
                CFURLCreateFromFileSystemRepresentation(
                    std::ptr::null(),
                    bytes.as_ptr(),
                    bytes.len() as isize,
                    1,
                )
            };
            if url.is_null() {
                return Bundle(std::ptr::null());
            }
            // SAFETY: `url` is a live CFURL.
            let bundle = unsafe { CFBundleCreate(std::ptr::null(), url) };
            // SAFETY: `url` was created above and is released once.
            unsafe { CFRelease(url) };
            Bundle(bundle)
        }
    }

    impl Drop for Bundle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: created by `CFBundleCreate`, released once.
                unsafe { CFRelease(self.0) };
            }
        }
    }
}

/// Loads the library at `path`, runs its entry hook and takes its factory.
fn load(given: &Path, file: &Path, main: MainThreadMarker) -> Result<ModuleData, Error> {
    let path = file;
    let (entry_name, exit_name, mandatory) = HOOKS;
    #[cfg(unix)]
    let (library, handle) = {
        // `RTLD_LAZY`, as the SDK's own host does.
        // SAFETY: loading a library runs its initializers, which a plugin library is trusted to make safe.
        let lib = unsafe {
            libloading::os::unix::Library::open(Some(&file), libloading::os::unix::RTLD_LAZY)
        }
        .map_err(|e| io_error(ErrorKind::Io, "the library could not be loaded", e))?;
        let handle = lib.into_raw();
        // SAFETY: `handle` came from `into_raw` just now and is turned back into the one owner.
        (
            Library::from(unsafe { libloading::os::unix::Library::from_raw(handle) }),
            handle,
        )
    };
    #[cfg(not(unix))]
    let (library, handle): (Library, *mut c_void) = (
        // SAFETY: as above.
        unsafe { Library::new(file) }
            .map_err(|e| io_error(ErrorKind::Io, "the library could not be loaded", e))?,
        std::ptr::null_mut(),
    );
    let _ = (handle, given);
    // SAFETY: the symbol's type is the SDK's `bool (*)()`.
    let exit = unsafe { library.get::<ExitFn>(exit_name) }.ok().map(|s| *s);
    // Both hooks are resolved before the entry hook runs, so a module that lacks one the OS requires never
    // runs its entry. Only the symbol's presence is read here, not called.
    // SAFETY: the symbol is looked up, not called, under a stand-in type.
    let has_entry = unsafe { library.get::<unsafe extern "C" fn()>(entry_name) }.is_ok();
    if mandatory && (!has_entry || exit.is_none()) {
        return Err(Error::new(
            Operation::Open,
            ErrorKind::Incompatible,
            "the library has no module entry or exit hook: it is not a VST 3 module",
        ));
    }
    // SAFETY: as above; the argument is the handle (Linux), the bundle (macOS) or none (Windows).
    #[cfg(target_os = "linux")]
    let entry_result =
        unsafe { library.get::<unsafe extern "C" fn(*mut c_void) -> bool>(entry_name) }
            .ok()
            .map(|entry| unsafe { entry(handle) });
    #[cfg(target_os = "macos")]
    let (_bundle, entry_result) = {
        let bundle = cf::Bundle::new(if given.is_dir() {
            given
        } else {
            file.ancestors().nth(3).unwrap_or(given)
        });
        // SAFETY: the symbol's type is the SDK's `bool (*)(CFBundleRef)`.
        let r = unsafe { library.get::<unsafe extern "C" fn(*const c_void) -> bool>(entry_name) }
            .ok()
            .map(|entry| unsafe { entry(bundle.0) });
        (bundle, r)
    };
    #[cfg(windows)]
    // SAFETY: the symbol's type is the SDK's `bool InitDll()`; the library stays loaded for the call.
    let entry_result = unsafe { library.get::<unsafe extern "C" fn() -> bool>(entry_name) }
        .ok()
        // SAFETY: as above; the entry runs once, on the main thread.
        .map(|entry| unsafe { entry() });
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let entry_result: Option<bool> = None;
    if entry_result == Some(false) {
        // The SDK's host leaks a library whose entry failed; the binding unloads it.
        return Err(Error::new(
            Operation::Open,
            ErrorKind::Refused,
            "the module's entry hook answered false",
        ));
    }
    // SAFETY: the symbol's type is the SDK's `IPluginFactory* GetPluginFactory()`.
    let factory = unsafe {
        library.get::<unsafe extern "C" fn() -> *mut IPluginFactory>(b"GetPluginFactory\0")
    };
    let factory = match factory {
        // SAFETY: the plugin's `GetPluginFactory`, called once after the entry hook.
        Ok(get) => unsafe { get() },
        Err(e) => {
            run_exit(exit);
            return Err(io_error(
                ErrorKind::Incompatible,
                "the library has no GetPluginFactory",
                e,
            ));
        }
    };
    let Some(factory) = NonNull::new(factory) else {
        run_exit(exit);
        return Err(Error::new(
            Operation::Open,
            ErrorKind::Malformed,
            "GetPluginFactory answered null",
        ));
    };
    Ok(ModuleData {
        path: path.to_path_buf(),
        main: main.thread(),
        factory,
        exit,
        context: OnceLock::new(),
        context_given: std::sync::atomic::AtomicBool::new(false),
        library: Some(library),
        lots: Mutex::new_initialized(Vec::new()),
    })
}

fn run_exit(exit: Option<ExitFn>) {
    if let Some(exit) = exit {
        // SAFETY: the exit hook of a library whose entry hook ran, called once.
        unsafe { exit() };
    }
}

fn release_slot(key: &SlotKey, slot: &Arc<PathSlot>) {
    let mut table = TABLE.lock();
    if Arc::strong_count(slot) == 2 && table.get(key).is_some_and(|held| Arc::ptr_eq(held, slot)) {
        table.remove(key);
    }
}

/// The module's binary and the bundle path helpers.
pub mod bundle {
    use std::path::{Path, PathBuf};

    use crate::error::{Error, ErrorKind, Operation};

    /// The architecture directory name of this build (`x86_64-linux`, `arm64-win`, ...), as the bundle
    /// layout names it: `None` on macOS, whose bundles have no architecture directory (one `Contents/MacOS`
    /// holds a universal binary), and on an architecture the layout does not name.
    #[must_use]
    pub fn architecture() -> Option<&'static str> {
        if cfg!(target_os = "macos") {
            None
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some("x86_64-linux")
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            Some("aarch64-linux")
        } else if cfg!(all(target_os = "linux", target_arch = "arm")) {
            Some("armv7l-linux")
        } else if cfg!(all(target_os = "linux", target_arch = "x86")) {
            Some("i386-linux")
        } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
            Some("x86_64-win")
        } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
            Some("arm64-win")
        } else if cfg!(all(target_os = "windows", target_arch = "x86")) {
            Some("x86-win")
        } else {
            None
        }
    }

    /// The path of the binary inside a `.vst3` bundle, by the layout of this OS ([`module_binary_for`]):
    ///
    /// - Linux: `<name>.vst3/Contents/<arch>-linux/<name>.so`;
    /// - Windows: `<name>.vst3/Contents/<arch>-win/<name>.vst3`;
    /// - macOS: `<name>.vst3/Contents/MacOS/<CFBundleExecutable>`, read from `Info.plist` (**this reads that
    ///   file**), else the bundle's name.
    ///
    /// `bundle` is the path the search found: the binary is named after its stem. The path is not checked to
    /// exist.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `bundle` has no file name; [`ErrorKind::Unsupported`] on an
    /// architecture the layout does not name.
    pub fn module_binary(bundle: &Path) -> Result<PathBuf, Error> {
        let os = crate::Os::current();
        let executable = (os == crate::Os::MacOs)
            .then(|| {
                std::fs::read_to_string(bundle.join("Contents").join("Info.plist"))
                    .ok()
                    .and_then(|plist| bundle_executable(&plist))
            })
            .flatten();
        module_binary_for(os, architecture(), bundle, executable.as_deref())
    }

    /// [`module_binary`] for `os`, from explicit values: a pure function, so every OS's layout is testable on
    /// any host.
    ///
    /// `architecture` is the name of the `Contents` subfolder ([`architecture`] gives this build's; `None` on
    /// macOS, which has none, and for an architecture the layout does not name). `executable` is the bundle's
    /// `CFBundleExecutable`, used on macOS only; `None` there names the binary after the bundle.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `bundle` has no file name; [`ErrorKind::Unsupported`] when `os` is not
    /// macOS and `architecture` is `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    /// use tutti_vst3::Os;
    /// use tutti_vst3::module::bundle::module_binary_for;
    ///
    /// let bundle = Path::new("Synth.vst3");
    /// let linux = module_binary_for(Os::Linux, Some("x86_64-linux"), bundle, None)?;
    /// assert_eq!(
    ///     linux,
    ///     bundle.join("Contents").join("x86_64-linux").join("Synth.so"),
    /// );
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn module_binary_for(
        os: crate::Os,
        architecture: Option<&str>,
        bundle: &Path,
        executable: Option<&str>,
    ) -> Result<PathBuf, Error> {
        let stem = bundle.file_stem().and_then(|s| s.to_str()).ok_or_else(|| {
            Error::new(
                Operation::Open,
                ErrorKind::InvalidInput,
                "the bundle path has no file name",
            )
        })?;
        let contents = bundle.join("Contents");
        let unsupported = || {
            Error::new(
                Operation::Open,
                ErrorKind::Unsupported,
                "the bundle layout names no directory for this architecture",
            )
        };
        Ok(match os {
            crate::Os::MacOs => contents.join("MacOS").join(executable.unwrap_or(stem)),
            crate::Os::Windows => contents
                .join(architecture.ok_or_else(unsupported)?)
                .join(format!("{stem}.vst3")),
            crate::Os::Linux => contents
                .join(architecture.ok_or_else(unsupported)?)
                .join(format!("{stem}.so")),
        })
    }

    /// `Contents/Resources/moduleinfo.json` of a bundle.
    #[must_use]
    pub fn module_info_path(bundle: &Path) -> PathBuf {
        bundle
            .join("Contents")
            .join("Resources")
            .join("moduleinfo.json")
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn bundle_executable(plist: &str) -> Option<String> {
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

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::Os;

        #[test]
        fn each_os_names_its_binary_by_the_portals_layout() {
            // Portal, Plugin Format: `Contents/<arch>-linux/<name>.so`, `Contents/<arch>-win/<name>.vst3`,
            // `Contents/MacOS/<executable>`.
            let b = Path::new("Synth.vst3");
            let contents = b.join("Contents");
            assert_eq!(
                module_binary_for(Os::Linux, Some("aarch64-linux"), b, Some("ignored")).unwrap(),
                contents.join("aarch64-linux").join("Synth.so")
            );
            assert_eq!(
                module_binary_for(Os::Windows, Some("arm64-win"), b, None).unwrap(),
                contents.join("arm64-win").join("Synth.vst3")
            );
            assert_eq!(
                module_binary_for(Os::MacOs, None, b, Some("SynthExe")).unwrap(),
                contents.join("MacOS").join("SynthExe")
            );
            assert_eq!(
                module_binary_for(Os::MacOs, Some("x86_64-linux"), b, None).unwrap(),
                contents.join("MacOS").join("Synth")
            );
        }

        #[test]
        fn a_layout_without_an_architecture_is_unsupported_off_macos() {
            let b = Path::new("Synth.vst3");
            for os in [Os::Linux, Os::Windows] {
                let e = module_binary_for(os, None, b, None).unwrap_err();
                assert_eq!(e.kind(), ErrorKind::Unsupported, "{os:?}");
            }
        }

        #[test]
        fn a_bundle_without_a_name_is_invalid_input() {
            let e = module_binary_for(Os::MacOs, None, Path::new("/"), None).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::InvalidInput);
        }
    }
}
