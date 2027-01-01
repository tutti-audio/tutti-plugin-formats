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
use crate::error::{Call, Error, ErrorKind};
use crate::factory::Factory;
use crate::parking::Lot;

/// What names one library file: its device and inode on unix (two hard links or bind mounts of one
/// file are one image to the loader, so one slot), its canonical path elsewhere.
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
/// Locked for a whole drain, so a caller that finds the list empty because another caller took it
/// waits for that caller's exit hooks to finish: the entry hook of a reopened image never runs
/// before the exit hook of the image it replaces, whichever thread the marker's holder is.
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
    bundle: Option<PathBuf>,
    main: MainThreadId,
    factory: NonNull<IPluginFactory>,
    exit: Option<ExitFn>,
    context: OnceLock<ComWrapper<FactoryContext>>,
    context_given: std::sync::atomic::AtomicBool,
    library: Option<Library>,
    /// The parked-object lots of the plugins made from this module, closed after the library is
    /// unloaded.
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

    /// The host context for `setHostContext`, the first time it is asked for; `None` after that: a
    /// module's factory is given its context once, by the first `Factory` of the module.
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

    /// Takes a plugin's lot, to close it when the module finishes: what the plugin holds no count on
    /// is freed then.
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
            lot.close();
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

/// A plugin file that has been loaded: the thing a factory and plugins come from.
///
/// A VST 3 *module* is a `.vst3` bundle folder, or a plain library file, containing the code of one
/// or more plugins. Loading it runs that code, so only open files you trust.
///
/// `Clone` adds a user of the library. Every plugin keeps a clone, so the library stays loaded
/// until the last plugin is dropped, even if you drop your own `Module` first. The module is
/// `Send + Sync`. Its entry and exit hooks run on the main thread, as described under
/// [Threads](crate#threads).
///
/// # Finding modules
///
/// Finding bundles is your app's. The binding names the folders a host searches ([`search_paths`])
/// and where a bundle's binary is ([`module_binary`]), and scans no folder (on macOS
/// `module_binary` reads the bundle's `Info.plist`). A bundle's `moduleinfo.json`
/// ([`module_info_path`]) lists its classes without loading it (the `moduleinfo` feature reads it).
///
/// # Threads
///
/// The entry hook runs in [`open`](Module::open), which takes a
/// [`MainThreadMarker`]. The SDK states no thread for the
/// exit hook, so the binding runs it on the main thread. When the last user drops on any other
/// thread, the library stays loaded, parked on a list, until the next main-thread call with a
/// marker ([`Module::open`], [`Module::factory`], [`Module::raw_factory`], or creating, closing or
/// dropping a plugin on the main thread) finishes it. A module opened again meanwhile never has its
/// entry hook run before the exit hook of the load it replaces.
///
/// [`search_paths`]: crate::search_paths
/// [`module_binary`]: crate::module_binary
/// [`module_info_path`]: crate::module_info_path
///
/// This follows the SDK's `public.sdk/source/vst/hosting/module*.{cpp,h}`.
///
/// # Examples
///
/// ```no_run
/// use tutti_vst3::Module;
/// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
///
/// let main = MainThreadMarker::new().expect("on the main thread");
/// let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
/// for class in module.factory(main).class_infos()? {
///     println!("{}", class?.name);
/// }
/// # Ok::<(), tutti_vst3::Error>(())
/// ```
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
    Error::with_source(Call::Open, kind, reason, source)
}

impl Module {
    /// Loads the module at `path`: a `.vst3` bundle folder, or a library file.
    ///
    /// For a bundle, the binary inside it is loaded ([`module_binary`](crate::module_binary)).
    ///
    /// The *entry hook* (`ModuleEntry`, `bundleEntry` or `InitDll`) runs once, when the first
    /// `Module` of a library is opened. A second `open` of a library that is loaded waits for the
    /// first and shares its result. Two paths to one file (a bundle and its binary, or two hard
    /// links) are one load. A library whose entry hook fails, or which then yields no factory, is
    /// unloaded, and in the second case the exit hook runs.
    ///
    /// The binary's name comes from the path as given, as the SDK derives it. A bundle that is a
    /// symlink to a versioned bundle (`Foo.vst3 -> Foo-1.2.vst3`) contains `Foo.so`, not
    /// `Foo-1.2.so`.
    ///
    /// # Errors
    ///
    /// The reason starts "open the module" and ends with `path`.
    ///
    /// - [`ErrorKind::Io`] if the path cannot be made absolute or resolved (it does not exist, or
    ///   it holds a NUL, which no file name does), or if the library cannot be loaded (the file is
    ///   not a library of this platform).
    /// - [`ErrorKind::Incompatible`] if the library has no mandatory entry or exit hook, or no
    ///   `GetPluginFactory`: it is not a VST 3 module.
    /// - [`ErrorKind::Refused`] if the entry hook answered `false`.
    /// - [`ErrorKind::Malformed`] if `GetPluginFactory` answered null.
    /// - [`ErrorKind::InvalidInput`] or [`ErrorKind::Unsupported`] if `path` is a folder whose
    ///   binary cannot be named, as [`module_binary`](crate::module_binary) fails (a path with no
    ///   file name, or an architecture the layout does not name).
    ///
    /// # Platform-specific behavior
    ///
    /// The entry hook is `ModuleEntry` on Linux, `bundleEntry` on macOS (both mandatory) and
    /// `InitDll` on Windows (optional).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::Module;
    /// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    ///
    /// let main = MainThreadMarker::new().expect("on the main thread");
    /// let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
    /// // A second open of the same file shares the first one's library.
    /// let again = Module::open(main, module.path())?;
    /// assert_eq!(again.path(), module.path());
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn open(main: MainThreadMarker, path: impl AsRef<Path>) -> Result<Module, Error> {
        let path = path.as_ref();
        Self::open_file(main, path).map_err(|error| error.naming(path))
    }

    fn open_file(main: MainThreadMarker, path: &Path) -> Result<Module, Error> {
        // The library's name comes from the bundle's path as given, as the SDK derives it (the stem of the
        // path for `Contents/<arch>-linux/<stem>.so`, module_linux.cpp `getSOPath`; the filename for
        // `Contents/<arch>-win/<filename>`, module_win32.cpp): a bundle that is a symlink to a versioned
        // bundle (`Foo.vst3 -> Foo-1.2.vst3`) holds `Foo.so`. Only the slot's identity is canonical.
        let given = std::path::absolute(path)
            .map_err(|e| io_error(ErrorKind::Io, "the module path cannot be made absolute", e))?;
        // The slot is keyed by the library file, so a bundle's path and its binary's path share one load and
        // one entry hook.
        let path = std::fs::canonicalize(library_file(&given)?)
            .map_err(|e| io_error(ErrorKind::Io, "the module path cannot be resolved", e))?;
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

    /// Returns the library file, in canonical form.
    ///
    /// It is the same for a bundle's path and its binary's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.data.path
    }

    /// Returns the bundle the module is in, as the first [`open`](Self::open) named it.
    ///
    /// Returns `None` for a module that is a single file.
    #[must_use]
    pub fn bundle(&self) -> Option<&Path> {
        self.data.bundle.as_deref()
    }

    /// Returns the module's factory, from which you list classes and create plugins.
    ///
    /// The factory borrows the module. Any number of them may exist at once.
    ///
    /// The first `Factory` of a module calls `setHostContext` once, if the factory has
    /// `IPluginFactory3`. That context answers `IHostApplication` only and carries no per-host
    /// state. The run loop and the rest reach a plugin through its own context, which
    /// [`Factory::create_plugin`] builds from a [`Host`](crate::Host).
    ///
    /// This call also runs any exit hook that a drop off the main thread left waiting.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::Module;
    /// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// let module = Module::open(main, path)?;
    /// assert!(module.factory(main).class_infos()?.len() > 0);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn factory(&self, main: MainThreadMarker) -> Factory<'_> {
        drain_pending(main);
        Factory::new(self, main)
    }

    /// Returns the module's classes that replace older ones, each with those it replaces.
    ///
    /// A project that asks for an old plugin that is no longer installed can be given the new one.
    /// The list is empty when the module names none.
    ///
    /// The list is read from the bundle's `moduleinfo.json`. A module without that file may have a
    /// factory class of [`Category::PluginCompatibility`](crate::Category::PluginCompatibility),
    /// which is asked instead.
    ///
    /// # Errors
    ///
    /// - "read the module info": [`ErrorKind::Io`] if the file cannot be read,
    ///   [`ErrorKind::InvalidInput`] if it is longer than [`MAX_BLOB_LEN`](crate::MAX_BLOB_LEN),
    ///   and [`ErrorKind::Malformed`] if it is not valid, with a
    ///   [`ModuleInfoError`](crate::ModuleInfoError) or the UTF-8 error as the source.
    /// - "read the compatibility information": those of
    ///   [`PluginCompatibility`](crate::PluginCompatibility), and [`ErrorKind::Malformed`] if what
    ///   the class writes is not valid.
    /// - Those of [`Factory::class_infos`]. A class whose info is an error is passed over.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::Module;
    /// # let main = tutti_vst3::tutti_rt_main_thread::MainThreadMarker::new().unwrap();
    /// let module = Module::open(main, "/usr/lib/vst3/Example.vst3")?;
    /// for replacement in module.compatibility(main)? {
    ///     println!("{} replaces {:?}", replacement.new_id, replacement.old_ids);
    /// }
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    #[cfg(feature = "moduleinfo")]
    pub fn compatibility(
        &self,
        main: MainThreadMarker,
    ) -> Result<Vec<crate::Compatibility>, Error> {
        crate::moduleinfo::compatibility(self, main)
    }

    /// Returns the module's `IPluginFactory` as an opaque pointer.
    ///
    /// Use it for a plugin interface this crate has no safe method for. The pointer is the module's
    /// own reference: it is valid while the module lives, and dropping the pointer releases
    /// nothing. A caller that keeps it longer adds a reference of its own.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::Module;
    /// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// let module = Module::open(main, path)?;
    /// let pointer = module.raw_factory(main);
    /// assert_eq!(module.raw_factory(main), pointer);
    /// # Ok(())
    /// # }
    /// ```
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
            Call::Open,
            ErrorKind::Incompatible,
            "the library has no module entry or exit hook, so it is not a VST 3 module",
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
            Call::Open,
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
            Call::Open,
            ErrorKind::Malformed,
            "GetPluginFactory answered null",
        ));
    };
    Ok(ModuleData {
        path: path.to_path_buf(),
        bundle: if given.is_dir() {
            Some(given.to_path_buf())
        } else {
            bundle_of(given).map(Path::to_path_buf)
        },
        main: main.thread(),
        factory,
        exit,
        context: OnceLock::new(),
        context_given: std::sync::atomic::AtomicBool::new(false),
        library: Some(library),
        lots: Mutex::new_initialized(Vec::new()),
    })
}

/// The bundle a binary is in: `<bundle>/Contents/<architecture>/<binary>`.
fn bundle_of(binary: &Path) -> Option<&Path> {
    let contents = binary.parent()?.parent()?;
    if contents.file_name()? == "Contents" {
        contents.parent()
    } else {
        None
    }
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

/// Where a bundle's binary and `moduleinfo.json` live.
///
/// The layout is the portal's "Plugin Format": `<name>.vst3/Contents/<arch>-linux/<name>.so` on
/// Linux, `<name>.vst3/Contents/<arch>-win/<name>.vst3` on Windows and
/// `<name>.vst3/Contents/MacOS/<executable>` on macOS. Each function is a pure function of its
/// arguments, except [`module_binary`](bundle::module_binary), which asks the file system which
/// candidate exists (and, on macOS, reads `Info.plist`); the others build the path of any OS on any
/// host, with that OS's separator.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use tutti_vst3::module_binary_for;
/// use tutti_vst3::Os;
///
/// let binary = module_binary_for(Os::Linux, Some("x86_64-linux"), "/p/Synth.vst3", None)?;
/// assert_eq!(binary.to_str(), Some("/p/Synth.vst3/Contents/x86_64-linux/Synth.so"));
/// # Ok::<(), tutti_vst3::Error>(())
/// ```
pub(crate) mod bundle {
    use std::path::{Path, PathBuf};

    use crate::error::{Call, Error, ErrorKind};

    use crate::search::{Os, join_in, stem_in};

    /// The `target_arch` of this build, as `cfg(target_arch)` spells it.
    const fn build_arch() -> &'static str {
        if cfg!(target_arch = "x86_64") {
            "x86_64"
        } else if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else if cfg!(target_arch = "arm64ec") {
            "arm64ec"
        } else if cfg!(target_arch = "arm") {
            "arm"
        } else if cfg!(target_arch = "x86") {
            "x86"
        } else if cfg!(target_arch = "riscv64") {
            "riscv64"
        } else if cfg!(target_arch = "s390x") {
            "s390x"
        } else if cfg!(target_arch = "loongarch64") {
            "loongarch64"
        } else {
            "unknown"
        }
    }

    /// Returns the architecture folders inside a bundle's `Contents` that a host opens, in the
    /// order it tries them.
    ///
    /// An *architecture* is the kind of processor, such as `x86_64`. The list is empty on macOS,
    /// whose bundles have no architecture folder (one `Contents/MacOS` contains a universal
    /// binary), and for an architecture the layout does not name. `target_arch` is spelled as
    /// `cfg(target_arch)` spells it.
    ///
    /// # Platform-specific behavior
    ///
    /// - Linux: `<uname -m>-linux`, that is `x86_64-linux`, `aarch64-linux`, `armv7l-linux`
    ///   (`arm`), `i386-linux` (`x86`), `riscv64-linux`, `s390x-linux`, `loongarch64-linux`
    ///   (`module_linux.cpp:129-153`).
    /// - Windows: `x86_64-win`, `arm64-win` (`aarch64`) and `x86-win` have one each. An `arm64ec`
    ///   host tries `arm64ec-win`, then `arm64x-win`, then `x86_64-win` (`module_win32.cpp:90-98`,
    ///   `:161-171`, `:287-298`), and the first that exists is the file the loader opens. A plain
    ///   `arm64` host tries only `arm64-win`, as the SDK does.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{bundle_architectures, Os};
    ///
    /// assert_eq!(
    ///     bundle_architectures(Os::Windows, "arm64ec"),
    ///     ["arm64ec-win", "arm64x-win", "x86_64-win"],
    /// );
    /// assert!(bundle_architectures(Os::MacOs, "aarch64").is_empty());
    /// ```
    #[must_use]
    pub fn bundle_architectures(os: Os, target_arch: &str) -> &'static [&'static str] {
        match (os, target_arch) {
            (Os::MacOs, _) => &[],
            (Os::Linux, "x86_64") => &["x86_64-linux"],
            (Os::Linux, "aarch64") => &["aarch64-linux"],
            (Os::Linux, "arm") => &["armv7l-linux"],
            (Os::Linux, "x86") => &["i386-linux"],
            (Os::Linux, "riscv64") => &["riscv64-linux"],
            (Os::Linux, "s390x") => &["s390x-linux"],
            (Os::Linux, "loongarch64") => &["loongarch64-linux"],
            (Os::Windows, "x86_64") => &["x86_64-win"],
            (Os::Windows, "aarch64") => &["arm64-win"],
            (Os::Windows, "arm64ec") => &["arm64ec-win", "arm64x-win", "x86_64-win"],
            (Os::Windows, "x86") => &["x86-win"],
            _ => &[],
        }
    }

    /// Returns the first architecture folder this build of the host opens, or `None` where the
    /// layout names none.
    ///
    /// It is the first of [`bundle_architectures`] for [`Os::current`].
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{bundle_architecture, Os};
    ///
    /// assert_eq!(bundle_architecture().is_none(), Os::current() == Os::MacOs);
    /// ```
    #[must_use]
    pub fn bundle_architecture() -> Option<&'static str> {
        bundle_architectures(Os::current(), build_arch())
            .first()
            .copied()
    }

    /// Returns the path of the binary inside a `.vst3` bundle, on this system.
    ///
    /// The binary is named after the bundle's stem, and `bundle` need not exist. If no candidate is
    /// a file, the first candidate is returned ([`module_binary_candidates`]).
    ///
    /// # Errors
    ///
    /// The reason starts "open the module".
    ///
    /// - [`ErrorKind::InvalidInput`] if `bundle` has no file name.
    /// - [`ErrorKind::Unsupported`] on an architecture the layout does not name.
    ///
    /// # Platform-specific behavior
    ///
    /// - Linux: `<name>.vst3/Contents/<arch>-linux/<name>.so`.
    /// - Windows: `<name>.vst3/Contents/<arch>-win/<name>.vst3`, the first of the host's
    ///   [`bundle_architectures`] that is a file (an `arm64ec` host falls back to `arm64x-win`,
    ///   then `x86_64-win`).
    /// - macOS: `<name>.vst3/Contents/MacOS/<CFBundleExecutable>`, read from `Info.plist` (**this
    ///   reads that file**), or else the bundle's name.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::module_binary;
    ///
    /// let binary = module_binary("/usr/lib/vst3/Example.vst3")?;
    /// println!("{}", binary.display());
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn module_binary(bundle: impl AsRef<Path>) -> Result<PathBuf, Error> {
        let bundle = bundle.as_ref();
        let os = Os::current();
        let executable = (os == Os::MacOs)
            .then(|| {
                std::fs::read_to_string(bundle.join("Contents").join("Info.plist"))
                    .ok()
                    .and_then(|plist| bundle_executable(&plist))
            })
            .flatten();
        let candidates = module_binary_candidates(os, build_arch(), bundle, executable.as_deref())?;
        Ok(first_existing(candidates, |p| p.is_file()))
    }

    /// The first of `candidates` for which `exists` holds, else the first. `candidates` is not
    /// empty.
    fn first_existing(candidates: Vec<PathBuf>, exists: impl Fn(&Path) -> bool) -> PathBuf {
        let found = candidates.iter().position(|p| exists(p)).unwrap_or(0);
        candidates.into_iter().nth(found).unwrap_or_default()
    }

    /// Returns every path [`module_binary`] may answer for a host of `target_arch` on `os`, in the
    /// order the loader tries them.
    ///
    /// It reads nothing from disk. `executable` is the bundle's `CFBundleExecutable`, used on macOS
    /// only.
    ///
    /// # Errors
    ///
    /// The reason starts "open the module".
    ///
    /// - [`ErrorKind::InvalidInput`] if `bundle` has no file name.
    /// - [`ErrorKind::Unsupported`] if `os` is not macOS and [`bundle_architectures`] names none.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{module_binary_candidates, Os};
    ///
    /// let list = module_binary_candidates(Os::Windows, "arm64ec", "C:\\Plugins\\Synth.vst3", None)?;
    /// assert_eq!(list.len(), 3);
    /// assert_eq!(
    ///     list[1].to_str(),
    ///     Some("C:\\Plugins\\Synth.vst3\\Contents\\arm64x-win\\Synth.vst3"),
    /// );
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn module_binary_candidates(
        os: Os,
        target_arch: &str,
        bundle: impl AsRef<Path>,
        executable: Option<&str>,
    ) -> Result<Vec<PathBuf>, Error> {
        let bundle = bundle.as_ref();
        if os == Os::MacOs {
            return Ok(vec![module_binary_for(os, None, bundle, executable)?]);
        }
        let architectures = bundle_architectures(os, target_arch);
        if architectures.is_empty() {
            // The bundle's name is checked first, as in `module_binary_for`.
            module_binary_for(os, None, bundle, executable)?;
        }
        architectures
            .iter()
            .map(|a| module_binary_for(os, Some(a), bundle, executable))
            .collect()
    }

    /// Returns the binary's path for one system and one architecture folder.
    ///
    /// It is [`module_binary`] built from explicit values, so it reads nothing and every system's
    /// layout can be computed on any system. The path is built with `os`'s separator.
    ///
    /// `architecture` is the name of the `Contents` subfolder (`None` on macOS, which has none).
    /// `executable` is the bundle's `CFBundleExecutable`, used on macOS only. `None` there names
    /// the binary after the bundle.
    ///
    /// # Errors
    ///
    /// The reason starts "open the module".
    ///
    /// - [`ErrorKind::InvalidInput`] if `bundle` has no file name.
    /// - [`ErrorKind::Unsupported`] if `os` is not macOS and `architecture` is `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{module_binary_for, Os};
    ///
    /// let linux = module_binary_for(Os::Linux, Some("x86_64-linux"), "/p/Synth.vst3", None)?;
    /// assert_eq!(linux.to_str(), Some("/p/Synth.vst3/Contents/x86_64-linux/Synth.so"));
    /// # Ok::<(), tutti_vst3::Error>(())
    /// ```
    pub fn module_binary_for(
        os: Os,
        architecture: Option<&str>,
        bundle: impl AsRef<Path>,
        executable: Option<&str>,
    ) -> Result<PathBuf, Error> {
        let bundle = bundle.as_ref();
        let stem = stem_in(os, bundle).ok_or_else(|| {
            Error::new(
                Call::Open,
                ErrorKind::InvalidInput,
                "the bundle path has no file name",
            )
        })?;
        let unsupported = || {
            Error::new(
                Call::Open,
                ErrorKind::Unsupported,
                "the bundle layout names no directory for this architecture",
            )
        };
        Ok(match os {
            Os::MacOs => join_in(
                os,
                bundle,
                &["Contents", "MacOS", executable.unwrap_or(&stem)],
            ),
            Os::Windows => join_in(
                os,
                bundle,
                &[
                    "Contents",
                    architecture.ok_or_else(unsupported)?,
                    &format!("{stem}.vst3"),
                ],
            ),
            Os::Linux => join_in(
                os,
                bundle,
                &[
                    "Contents",
                    architecture.ok_or_else(unsupported)?,
                    &format!("{stem}.so"),
                ],
            ),
        })
    }

    /// Returns where a bundle keeps its `moduleinfo.json`: `Contents/Resources/moduleinfo.json`.
    ///
    /// The file lists the bundle's plugins without loading it, and the `moduleinfo` feature reads
    /// it. The path is joined with the system's separator and need not exist.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::module_info_path;
    ///
    /// let path = module_info_path("Synth.vst3");
    /// assert!(path.ends_with("Contents/Resources/moduleinfo.json"));
    /// ```
    #[must_use]
    pub fn module_info_path(bundle: impl AsRef<Path>) -> PathBuf {
        let bundle = bundle.as_ref();
        bundle
            .join("Contents")
            .join("Resources")
            .join("moduleinfo.json")
    }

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

        fn text(path: &Path) -> &str {
            path.to_str().unwrap()
        }

        #[test]
        fn each_os_names_its_binary_by_the_portals_layout() {
            // Portal, Plugin Format: `Contents/<arch>-linux/<name>.so`, `Contents/<arch>-win/<name>.vst3`,
            // `Contents/MacOS/<executable>`; each with its own OS's separator on every host.
            let b = Path::new("/p/Synth.vst3");
            assert_eq!(
                text(
                    &module_binary_for(Os::Linux, Some("aarch64-linux"), b, Some("ignored"))
                        .unwrap()
                ),
                "/p/Synth.vst3/Contents/aarch64-linux/Synth.so"
            );
            let w = Path::new("C:\\p\\Synth.vst3");
            assert_eq!(
                text(&module_binary_for(Os::Windows, Some("arm64-win"), w, None).unwrap()),
                "C:\\p\\Synth.vst3\\Contents\\arm64-win\\Synth.vst3"
            );
            assert_eq!(
                text(&module_binary_for(Os::MacOs, None, b, Some("SynthExe")).unwrap()),
                "/p/Synth.vst3/Contents/MacOS/SynthExe"
            );
            assert_eq!(
                text(&module_binary_for(Os::MacOs, Some("x86_64-linux"), b, None).unwrap()),
                "/p/Synth.vst3/Contents/MacOS/Synth"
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
            let e = module_binary_for(Os::MacOs, None, "/", None).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::InvalidInput);
            let e = module_binary_candidates(Os::Linux, "unknown", "/", None).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::InvalidInput);
        }

        #[test]
        fn every_hosts_architecture_list_is_the_sdks() {
            // module_linux.cpp:129-153 (`<uname -m>-linux`); module_win32.cpp:90-98, :161-171, :287-298.
            let rows: [(Os, &str, &[&str]); 14] = [
                (Os::Linux, "x86_64", &["x86_64-linux"]),
                (Os::Linux, "aarch64", &["aarch64-linux"]),
                (Os::Linux, "arm", &["armv7l-linux"]),
                (Os::Linux, "x86", &["i386-linux"]),
                (Os::Linux, "riscv64", &["riscv64-linux"]),
                (Os::Linux, "s390x", &["s390x-linux"]),
                (Os::Linux, "loongarch64", &["loongarch64-linux"]),
                (Os::Windows, "x86_64", &["x86_64-win"]),
                (Os::Windows, "aarch64", &["arm64-win"]),
                (
                    Os::Windows,
                    "arm64ec",
                    &["arm64ec-win", "arm64x-win", "x86_64-win"],
                ),
                (Os::Windows, "x86", &["x86-win"]),
                (Os::Windows, "mips", &[]),
                (Os::MacOs, "aarch64", &[]),
                (Os::Linux, "mips", &[]),
            ];
            for (os, arch, expected) in rows {
                assert_eq!(bundle_architectures(os, arch), expected, "{os:?} {arch}");
            }
        }

        #[test]
        fn an_arm64ec_host_lists_three_binaries_in_the_sdks_order() {
            let b = Path::new("C:\\p\\Synth.vst3");
            let list: Vec<_> = module_binary_candidates(Os::Windows, "arm64ec", b, None)
                .unwrap()
                .into_iter()
                .map(|p| p.to_str().unwrap().to_owned())
                .collect();
            assert_eq!(
                list,
                [
                    "C:\\p\\Synth.vst3\\Contents\\arm64ec-win\\Synth.vst3",
                    "C:\\p\\Synth.vst3\\Contents\\arm64x-win\\Synth.vst3",
                    "C:\\p\\Synth.vst3\\Contents\\x86_64-win\\Synth.vst3",
                ]
            );
            // The other hosts have one candidate each; macOS has one without an architecture.
            for (os, arch) in [
                (Os::Windows, "aarch64"),
                (Os::Windows, "x86_64"),
                (Os::Linux, "x86_64"),
            ] {
                assert_eq!(
                    module_binary_candidates(os, arch, b, None).unwrap().len(),
                    1
                );
            }
            let mac =
                module_binary_candidates(Os::MacOs, "aarch64", "/p/S.vst3", Some("E")).unwrap();
            assert_eq!(mac.len(), 1);
            assert_eq!(text(&mac[0]), "/p/S.vst3/Contents/MacOS/E");
            let none = module_binary_candidates(Os::Windows, "mips", b, None).unwrap_err();
            assert_eq!(none.kind(), ErrorKind::Unsupported);
        }

        #[test]
        fn the_first_candidate_that_exists_wins_else_the_first() {
            let list = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
            let all = list(&["a", "b", "c"]);
            assert_eq!(
                first_existing(all.clone(), |p| p == Path::new("b")),
                Path::new("b")
            );
            assert_eq!(first_existing(all.clone(), |_| true), Path::new("a"));
            assert_eq!(
                first_existing(all.clone(), |p| p != Path::new("a")),
                Path::new("b")
            );
            assert_eq!(first_existing(all, |_| false), Path::new("a"));
        }

        #[test]
        fn every_target_this_repository_builds_for_names_an_architecture_but_macos() {
            // Every target this repository builds for names an architecture, except macOS.
            assert_eq!(bundle_architecture().is_none(), cfg!(target_os = "macos"));
        }
    }
}
