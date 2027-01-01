//! A private copy of the test plugin's library inside a per-OS VST 3 bundle, what a test reads from the
//! library, and the rigs the tests start from.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use libloading::Library;
use tutti_buffers::{Float, MaxBlock};
use tutti_rt_main_thread::MainThreadMarker;
use tutti_units::{SampleRate, Samples};
use tutti_vst3::{
    Active, BlockCapacity, ChangeCapacity, ClassId, EventCapacity, Factory, Host, Inactive, Module,
    Plugin, ProcessSetup, Processor,
};
use tutti_vst3_test_plugin::{Counts, Record, ext};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// The frames of a block.
pub(crate) const FRAMES: usize = 64;
/// The largest block of a setup.
pub(crate) const MAX_BLOCK: usize = 256;
/// The rate of a setup.
pub(crate) const RATE: f64 = 48_000.0;

/// The newest modification time under `path`, files only.
fn newest_source(path: &Path) -> std::time::SystemTime {
    let mut newest = std::time::UNIX_EPOCH;
    for entry in std::fs::read_dir(path).expect("read the test plugin's sources") {
        let path = entry.expect("a directory entry").path();
        let modified = if path.is_dir() {
            newest_source(&path)
        } else {
            modified(&path)
        };
        newest = newest.max(modified);
    }
    newest
}

fn modified(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .expect("a modification time")
}

/// The built library, which must be newer than every source of the test plugin: a library older than its
/// sources is an image of some earlier commit, and the tests would run against that.
fn built_library() -> PathBuf {
    let library = find_built_library();
    let plugin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testing/tutti-vst3-test-plugin");
    let sources = newest_source(&plugin.join("src")).max(modified(&plugin.join("Cargo.toml")));
    assert!(
        modified(&library) >= sources,
        "{} is older than the test plugin's sources: rebuild it with `cargo build -p tutti-vst3-test-plugin`",
        library.display()
    );
    library
}

fn find_built_library() -> PathBuf {
    let exe = std::env::current_exe().expect("the test executable's path");
    let name = format!(
        "{}tutti_vst3_test_plugin{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    // The library sits in the profile directory, above the directory the test executable is built in.
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "{name} is not above {}: build it (`cargo build -p tutti-vst3-test-plugin`) before the tests",
                exe.display()
            )
        })
}

/// The architecture directory of a bundle on this OS, as the VST 3 bundle layout names it.
fn architecture() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-linux",
        ("linux", "aarch64") => "aarch64-linux",
        ("windows", "x86_64") => "x86_64-win",
        ("windows", "aarch64") => "arm64-win",
        // A macOS bundle has no architecture directory: `binary_in` does not ask.
        _ => "unused-on-this-os",
    }
}

/// The binary of the bundle `bundle` named `name`, by the layout of this OS (spelled out here, so a test can
/// check the library's own reading of it against it).
pub(crate) fn binary_in(bundle: &Path, name: &str) -> PathBuf {
    let contents = bundle.join("Contents");
    if cfg!(target_os = "macos") {
        contents.join("MacOS").join(name)
    } else if cfg!(windows) {
        contents.join(architecture()).join(format!("{name}.vst3"))
    } else {
        contents.join(architecture()).join(format!("{name}.so"))
    }
}

/// The bundle's name (and the executable's, on macOS).
pub(crate) const BUNDLE: &str = "TuttiTest";

/// The test plugin's library, copied into a bundle of its own and loaded a second time by the test, so the
/// test reads the plugin's records and sets its script on the very image the host loads (one path is one
/// image).
pub(crate) struct Lib {
    pub(crate) dir: PathBuf,
    pub(crate) bundle: PathBuf,
    pub(crate) binary: PathBuf,
    library: Library,
}

impl Lib {
    /// A bundle holding a copy of the plugin.
    pub(crate) fn new() -> Lib {
        Lib::with_bytes(|_| {})
    }

    /// A bundle holding a copy of the plugin whose bytes `patch` rewrites.
    pub(crate) fn with_bytes(patch: impl FnOnce(&mut Vec<u8>)) -> Lib {
        Lib::build("", patch)
    }

    /// A bundle in a directory whose name holds `tag`, which scripts the plugin by its path: it lists one
    /// malformed class when the path holds `bad-class`.
    pub(crate) fn tagged(tag: &str) -> Lib {
        Lib::build(tag, |_| {})
    }

    fn build(tag: &str, patch: impl FnOnce(&mut Vec<u8>)) -> Lib {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "tutti-vst3-test-{tag}{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let bundle = dir.join(format!("{BUNDLE}.vst3"));
        let binary = binary_in(&bundle, BUNDLE);
        std::fs::create_dir_all(binary.parent().expect("the binary has a directory"))
            .expect("a bundle directory");
        #[cfg(target_os = "macos")]
        std::fs::write(
            bundle.join("Contents").join("Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n\
                 <key>CFBundleExecutable</key><string>{BUNDLE}</string>\n\
                 <key>CFBundleIdentifier</key><string>invalid.tutti.test</string>\n\
                 <key>CFBundlePackageType</key><string>BNDL</string>\n</dict></plist>\n"
            ),
        )
        .expect("an Info.plist");
        let mut bytes = std::fs::read(built_library()).expect("read the test plugin");
        patch(&mut bytes);
        std::fs::write(&binary, bytes).expect("write the test plugin");
        // SAFETY: loading the test plugin runs the initializers of a Rust library, which do nothing.
        let library = unsafe { Library::new(&binary) }.expect("load the copy");
        let lib = Lib {
            dir,
            bundle,
            binary,
            library,
        };
        lib.reset();
        lib
    }

    /// Opens the bundle as the host binding does.
    pub(crate) fn open(&self) -> Module {
        Module::open(marker(), &self.bundle).expect("open the test plugin's bundle")
    }

    fn symbol<T: Copy>(&self, name: &[u8]) -> T {
        // SAFETY: every caller names one of the plugin's `tutti_test_*` functions and gives its exact type.
        unsafe { *self.library.get::<T>(name).expect("a test symbol") }
    }

    /// What the plugin recorded since the last call, oldest first.
    pub(crate) fn records(&self) -> Vec<Record> {
        let take: unsafe extern "C" fn(*mut Record) -> bool =
            self.symbol(b"tutti_test_take_record\0");
        let mut all = Vec::new();
        let mut r = Record::default();
        // SAFETY: `r` is a writable `Record`.
        while unsafe { take(&raw mut r) } {
            all.push(r);
        }
        all
    }

    /// The records of one kind (the others are discarded).
    pub(crate) fn of_kind(&self, kind: u32) -> Vec<Record> {
        self.records()
            .into_iter()
            .filter(|r| r.kind == kind)
            .collect()
    }

    /// The oldest text a `TEXT` record announced, as UTF-16 units.
    pub(crate) fn take_text(&self) -> Option<Vec<u16>> {
        let take: unsafe extern "C" fn(*mut u16, u32) -> i32 =
            self.symbol(b"tutti_test_take_text\0");
        let mut buf = vec![0u16; 1024];
        // SAFETY: `buf` is writable for the `cap` units given.
        let n = unsafe { take(buf.as_mut_ptr(), 1024) };
        let n = usize::try_from(n).ok()?;
        buf.truncate(n.min(1024));
        Some(buf)
    }

    pub(crate) fn counts(&self) -> Counts {
        let counts: unsafe extern "C" fn(*mut Counts) = self.symbol(b"tutti_test_counts\0");
        let mut c = Counts::default();
        // SAFETY: `c` is a writable `Counts`.
        unsafe { counts(&raw mut c) };
        c
    }

    /// The thread id the records of the calling thread carry.
    pub(crate) fn current_thread(&self) -> u64 {
        let f: extern "C" fn() -> u64 = self.symbol(b"tutti_test_current_thread\0");
        f()
    }

    /// Chooses the optional interfaces and modes (`ext` bits).
    pub(crate) fn set_exts(&self, bits: u32) {
        let f: extern "C" fn(u32) = self.symbol(b"tutti_test_set_exts\0");
        f(bits);
    }

    /// Makes the compatibility class write JSON that is no list of entries.
    #[cfg(feature = "moduleinfo")]
    pub(crate) fn break_compat_json(&self) {
        let f: extern "C" fn(bool) = self.symbol(b"tutti_test_break_compat_json\0");
        f(true);
    }

    /// Makes the factory list `count` classes, 0 for its own number.
    pub(crate) fn set_class_count(&self, count: i32) {
        let f: extern "C" fn(i32) = self.symbol(b"tutti_test_set_class_count\0");
        f(count);
    }

    /// Chooses the malformed answers (`fault` bits).
    pub(crate) fn set_fault(&self, bits: u64) {
        let f: extern "C" fn(u64) = self.symbol(b"tutti_test_set_fault\0");
        f(bits);
    }

    /// Chooses which interfaces of the plugin's `extras` answer (`extra_ext` bits).
    pub(crate) fn set_extra_exts(&self, bits: u32) {
        let f: extern "C" fn(u32) = self.symbol(b"tutti_test_set_extra_exts\0");
        f(bits);
    }

    /// Chooses the malformed answers of the plugin's `extras` (`extra_fault` bits).
    pub(crate) fn set_extra_fault(&self, bits: u64) {
        let f: extern "C" fn(u64) = self.symbol(b"tutti_test_set_extra_fault\0");
        f(bits);
    }

    /// The bytes the last data call of the plugin's `extras` read; `None` if none did.
    pub(crate) fn extra_received(&self) -> Option<Vec<u8>> {
        let f: unsafe extern "C" fn(*mut u8, u32) -> i64 =
            self.symbol(b"tutti_test_extra_received\0");
        // SAFETY: a null buffer asks for the length only; the second call gives room for it.
        unsafe {
            let len = f(std::ptr::null_mut(), 0);
            let len = usize::try_from(len).ok()?;
            let mut bytes = vec![0u8; len];
            f(bytes.as_mut_ptr(), len as u32);
            Some(bytes)
        }
    }

    /// Reads from (`op` 0, the `tresult`) or lets go of (`op` 1) the attribute list the plugin kept; -1000 if
    /// none is kept.
    pub(crate) fn extra_kept(&self, op: u32) -> i32 {
        let f: unsafe extern "C" fn(u32) -> i32 = self.symbol(b"tutti_test_extra_kept\0");
        // SAFETY: the plugin reads or releases its own kept list.
        unsafe { f(op) }
    }

    /// Chooses the editor view's optional interfaces and modes (`view_ext` bits).
    pub(crate) fn set_view_exts(&self, bits: u32) {
        let f: extern "C" fn(u32) = self.symbol(b"tutti_test_set_view_exts\0");
        f(bits);
    }

    /// Chooses the editor view's malformed answers and behaviours (`view_fault` bits).
    pub(crate) fn set_view_fault(&self, bits: u64) {
        let f: extern "C" fn(u64) = self.symbol(b"tutti_test_set_view_fault\0");
        f(bits);
    }

    /// Makes the plugin call the host's frame, run loop or context menu from the calling thread
    /// (`view_call::*`): the answer and the `VIEW_CALL` record.
    pub(crate) fn view_call(&self, kind: u32, a: i64, b: i64, c: i64) -> (i32, Record) {
        let f: unsafe extern "C" fn(u32, i64, i64, i64, *mut Record) -> i32 =
            self.symbol(b"tutti_test_view_call\0");
        let mut r = Record::default();
        // SAFETY: `r` is a writable `Record`.
        let t = unsafe { f(kind, a, b, c, &raw mut r) };
        (t, r)
    }

    /// The same, on a thread of its own.
    pub(crate) fn view_call_elsewhere(&self, kind: u32, a: i64, b: i64, c: i64) -> i32 {
        std::thread::scope(|s| {
            s.spawn(|| self.view_call(kind, a, b, c).0)
                .join()
                .expect("the thread did not panic")
        })
    }

    /// Overrides the `tresult` of the call `call` (`NO_OVERRIDE` undoes it).
    pub(crate) fn set_result(&self, call: u32, tresult: i32) {
        let f: extern "C" fn(u32, i32) = self.symbol(b"tutti_test_set_result\0");
        f(call, tresult);
    }

    pub(crate) fn set_latency(&self, samples: u32) {
        let f: extern "C" fn(u32) = self.symbol(b"tutti_test_set_latency\0");
        f(samples);
    }

    pub(crate) fn set_tail(&self, samples: u32) {
        let f: extern "C" fn(u32) = self.symbol(b"tutti_test_set_tail\0");
        f(samples);
    }

    /// Chooses what the plugin does with the data exchange (`dx_ext` bits) and which of its calls break the
    /// header (`dx_fault` bits).
    pub(crate) fn dx_script(&self, ext: u32, fault: u64) {
        let f: extern "C" fn(u32, u64) = self.symbol(b"tutti_test_set_dx\0");
        f(ext, fault);
    }

    /// Chooses the queue the plugin opens: block size, blocks, alignment, user context, and how many blocks
    /// each `process` locks.
    pub(crate) fn dx_config(
        &self,
        block_size: u32,
        blocks: u32,
        alignment: u32,
        user_context: u32,
        per_process: u32,
    ) {
        let f: extern "C" fn(u32, u32, u32, u32, u32) = self.symbol(b"tutti_test_dx_config\0");
        f(block_size, blocks, alignment, user_context, per_process);
    }

    /// Makes the plugin call the host's `IDataExchangeHandler` from the calling thread (`dx_call::*`): the
    /// answer and the `DX_CALL` record.
    pub(crate) fn dx_call(&self, kind: u32, a: i64) -> (i32, Record) {
        let f: unsafe extern "C" fn(u32, i64, *mut Record) -> i32 =
            self.symbol(b"tutti_test_dx_call\0");
        let mut r = Record::default();
        // SAFETY: `r` is a writable `Record`.
        let t = unsafe { f(kind, a, &raw mut r) };
        (t, r)
    }

    /// The same, on a thread of its own.
    pub(crate) fn dx_call_elsewhere(&self, kind: u32, a: i64) -> i32 {
        std::thread::scope(|s| {
            s.spawn(|| self.dx_call(kind, a).0)
                .join()
                .expect("the thread did not panic")
        })
    }

    /// Restores the default script.
    pub(crate) fn reset(&self) {
        let f: extern "C" fn() = self.symbol(b"tutti_test_reset\0");
        f();
    }

    /// The class id the plugin reports for `index` (`class::*`).
    pub(crate) fn class_tuid(&self, index: u32) -> [u8; 16] {
        let f: unsafe extern "C" fn(u32, *mut u8) -> bool = self.symbol(b"tutti_test_class_tuid\0");
        let mut out = [0u8; 16];
        // SAFETY: `out` is 16 writable bytes.
        assert!(unsafe { f(index, out.as_mut_ptr()) }, "a class index");
        out
    }

    /// Makes the plugin call the host from the calling thread: the `tresult` and the `HOST_CALL` record.
    pub(crate) fn host_call(&self, kind: u32, a: i64, b: f64) -> (i32, Record) {
        let f: unsafe extern "C" fn(u32, i64, f64, *mut Record) -> i32 =
            self.symbol(b"tutti_test_host_call\0");
        let mut r = Record::default();
        // SAFETY: `r` is a writable `Record`.
        let t = unsafe { f(kind, a, b, &raw mut r) };
        (t, r)
    }

    /// The same, on a thread of its own.
    pub(crate) fn host_call_elsewhere(&self, kind: u32, a: i64, b: f64) -> (i32, Record) {
        std::thread::scope(|s| {
            s.spawn(|| self.host_call(kind, a, b))
                .join()
                .expect("the thread did not panic")
        })
    }

    /// Calls the kept process-time object `kind` names: the answer and the `RETAINED_CALL` record.
    pub(crate) fn retained_call(&self, kind: u32, a: i64) -> (i32, Record) {
        let f: unsafe extern "C" fn(u32, i64, *mut Record) -> i32 =
            self.symbol(b"tutti_test_retained_call\0");
        let mut r = Record::default();
        // SAFETY: `r` is a writable `Record`.
        let t = unsafe { f(kind, a, &raw mut r) };
        (t, r)
    }

    /// The bytes the last state call of `which` read (`tutti_vst3_test_plugin::which`); `None` if none did.
    pub(crate) fn received_state(&self, which: u32) -> Option<Vec<u8>> {
        let f: unsafe extern "C" fn(u32, *mut u8, u32) -> i64 =
            self.symbol(b"tutti_test_received_state\0");
        // SAFETY: a null buffer asks for the length only; the second call gives room for it.
        unsafe {
            let len = f(which, std::ptr::null_mut(), 0);
            let len = usize::try_from(len).ok()?;
            let mut bytes = vec![0u8; len];
            f(which, bytes.as_mut_ptr(), len as u32);
            Some(bytes)
        }
    }

    /// Chooses what `getState` writes: `which` 0 the component's, 1 the controller's.
    pub(crate) fn set_state(&self, which: u32, bytes: &[u8]) {
        let f: unsafe extern "C" fn(u32, *const u8, u32) = self.symbol(b"tutti_test_set_state\0");
        // SAFETY: `bytes` is readable for its length.
        unsafe { f(which, bytes.as_ptr(), bytes.len() as u32) }
    }

    /// Writes to the stream `STATE_KEEP_STREAM` kept, after its call: the host's answer, -1 if none is kept.
    pub(crate) fn state_late_write(&self) -> i32 {
        let f: extern "C" fn() -> i32 = self.symbol(b"tutti_test_state_late_write\0");
        f()
    }

    /// Releases the stream `STATE_KEEP_STREAM` kept.
    pub(crate) fn state_release(&self) {
        let f: extern "C" fn() = self.symbol(b"tutti_test_state_release\0");
        f();
    }

    /// Sets the state script: `[phase, op, a, b]` steps run on the stream of every state call.
    pub(crate) fn state_script(&self, steps: &[[i64; 4]]) {
        let f: unsafe extern "C" fn(*const i64, u32) = self.symbol(b"tutti_test_state_script\0");
        // SAFETY: `steps` is readable for its length, four `i64`s a step.
        unsafe { f(steps.as_ptr().cast(), steps.len() as u32) }
    }

    /// Reads the message `MESSAGE_KEEP` kept (a `KEPT_MESSAGE` record); false if none is kept.
    pub(crate) fn kept_message_read(&self) -> bool {
        let f: unsafe extern "C" fn() -> bool = self.symbol(b"tutti_test_kept_message_read\0");
        // SAFETY: the plugin reads its own kept message.
        unsafe { f() }
    }

    /// Lets the kept message go.
    pub(crate) fn kept_message_release(&self) {
        let f: extern "C" fn() = self.symbol(b"tutti_test_kept_message_release\0");
        f();
    }

    /// Takes one more reference to each kept process-time object, never given back; how many it held.
    pub(crate) fn hold_kept(&self) -> u32 {
        let f: extern "C" fn() -> u32 = self.symbol(b"tutti_test_hold_kept\0");
        f()
    }

    /// Takes a reference to the component handler that is never given back; whether there was one.
    pub(crate) fn hold_handler(&self) -> bool {
        let f: extern "C" fn() -> bool = self.symbol(b"tutti_test_hold_handler\0");
        f()
    }

    /// Releases each kept process-time object `n + 1` times in all.
    pub(crate) fn over_release(&self, n: u32) {
        let f: extern "C" fn(u32) = self.symbol(b"tutti_test_over_release\0");
        f(n);
    }
}

/// A library built for one test from a few lines of source, exporting exactly the module symbols asked for: a
/// library that lacks a symbol really lacks it, on every OS's loader (a byte-patched name would leave the
/// macOS export trie, which `dlsym` reads, intact).
pub(crate) struct Bare {
    dir: PathBuf,
    pub(crate) bundle: PathBuf,
}

impl Bare {
    /// A bundle whose library exports the OS's entry hook, its exit hook and `GetPluginFactory` (which
    /// answers null) as asked.
    pub(crate) fn new(entry: bool, exit: bool, factory: bool) -> Bare {
        let (entry_name, exit_name, abi, entry_args) = if cfg!(target_os = "macos") {
            ("bundleEntry", "bundleExit", "C", "_bundle: *mut u8")
        } else if cfg!(windows) {
            ("InitDll", "ExitDll", "system", "")
        } else {
            ("ModuleEntry", "ModuleExit", "C", "_handle: *mut u8")
        };
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "tutti-vst3-bare-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // Each hook appends its name to `hooks.log`, so a test sees which ran.
        let log = dir.join("hooks.log");
        let mut source = format!(
            "fn log(what: &str) {{ use std::io::Write; if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open({:?}) {{ let _ = writeln!(f, \"{{what}}\"); }} }}\n",
            log.to_str().expect("a UTF-8 path")
        );
        for (wanted, name, args, result, value) in [
            (
                entry,
                entry_name,
                entry_args,
                "bool",
                "log(\"entry\"); true",
            ),
            (exit, exit_name, "", "bool", "log(\"exit\"); true"),
            (
                factory,
                "GetPluginFactory",
                "",
                "*mut u8",
                "std::ptr::null_mut()",
            ),
        ] {
            if wanted {
                source += &format!(
                    "#[unsafe(no_mangle)] pub extern \"{abi}\" fn {name}({args}) -> {result} {{ {value} }}\n"
                );
            }
        }
        let bundle = dir.join(format!("{BUNDLE}.vst3"));
        let binary = binary_in(&bundle, BUNDLE);
        std::fs::create_dir_all(binary.parent().expect("the binary has a directory"))
            .expect("a bundle directory");
        #[cfg(target_os = "macos")]
        std::fs::write(
            bundle.join("Contents").join("Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n\
                 <key>CFBundleExecutable</key><string>{BUNDLE}</string>\n\
                 <key>CFBundleIdentifier</key><string>invalid.tutti.test</string>\n\
                 <key>CFBundlePackageType</key><string>BNDL</string>\n</dict></plist>\n"
            ),
        )
        .expect("an Info.plist");
        let src = dir.join("bare.rs");
        std::fs::write(&src, source).expect("the source");
        let status = std::process::Command::new("rustc")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "--edition",
                "2024",
                "--crate-type",
                "cdylib",
                "--crate-name",
                "bare",
            ])
            .args(["-A", "warnings", "-o"])
            .arg(&binary)
            .arg(&src)
            .status()
            .expect("rustc runs");
        assert!(status.success(), "rustc built the bare library");
        Bare { dir, bundle }
    }

    /// The hooks that ran, in order (`"entry"`, `"exit"`).
    pub(crate) fn hooks_run(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("hooks.log"))
            .map(|log| log.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }
}

impl Drop for Bare {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(crate) fn marker() -> MainThreadMarker {
    // SAFETY: a test is the host's main thread: it makes every main-thread call itself.
    unsafe { MainThreadMarker::new_unchecked() }
}

pub(crate) fn host() -> Host {
    Host::new(marker(), "tests").expect("a host")
}

pub(crate) fn class(bytes: [u8; 16]) -> ClassId {
    ClassId::from_bytes(bytes)
}

/// Creates the plugin of `class` of the bundle, with `host`.
pub(crate) fn make_with(lib: &Lib, class_bytes: [u8; 16], host: &Host) -> Plugin<Inactive> {
    let module = lib.open();
    let factory: Factory<'_> = module.factory(marker());
    factory
        .create_plugin(host, &class(class_bytes))
        .expect("create the plugin")
}

pub(crate) fn make(lib: &Lib, class_bytes: [u8; 16]) -> Plugin<Inactive> {
    make_with(lib, class_bytes, &host())
}

pub(crate) fn setup() -> ProcessSetup {
    ProcessSetup::new(
        MaxBlock::new(Samples::new(MAX_BLOCK)).expect("a block"),
        SampleRate::new(RATE).expect("a rate"),
    )
}

pub(crate) fn capacities() -> (BlockCapacity, BlockCapacity) {
    let block = BlockCapacity::new(EventCapacity::new(32, 1024), ChangeCapacity::new(4, 8));
    (block, block)
}

/// An activated plugin and its audio side, with the plugin's script of the test.
pub(crate) struct Rig {
    pub(crate) processor: Processor,
    pub(crate) plugin: Plugin<Active>,
    pub(crate) lib: Lib,
}

/// An activated plugin of `class_bytes` for samples of type `F` in `setup`, its default buses active.
pub(crate) fn rig_with<F: Float>(
    lib: Lib,
    class_bytes: [u8; 16],
    setup: ProcessSetup,
    change_capacity: ChangeCapacity,
) -> Rig {
    let plugin = make(&lib, class_bytes);
    let mut plugin = plugin
        .setup_processing::<F>(setup)
        .expect("set up processing");
    plugin.activate_default_buses().expect("default buses");
    let (mut block, _) = capacities();
    block.changes = change_capacity;
    let (plugin, processor) = plugin.activate(block, block).expect("activate the plugin");
    Rig {
        processor,
        plugin,
        lib,
    }
}

pub(crate) fn rig<F: Float>(class_bytes: [u8; 16]) -> Rig {
    rig_with::<F>(Lib::new(), class_bytes, setup(), capacities().1.changes)
}

/// The rig with the script `exts` already chosen (the bits `process` reads are read per block).
pub(crate) fn rig_with_exts<F: Float>(class_bytes: [u8; 16], exts: u32) -> Rig {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | exts);
    rig_with::<F>(lib, class_bytes, setup(), capacities().1.changes)
}

/// The call an error names: the text before the first colon of its reason.
pub(crate) fn call_of(error: &tutti_vst3::Error) -> &str {
    error
        .reason()
        .split_once(": ")
        .expect("a reason names its call")
        .0
}
