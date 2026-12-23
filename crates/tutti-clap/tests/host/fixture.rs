//! A private copy of the test plugin's library, and what a test reads from it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use libloading::Library;
use tutti_buffers::Float;
use tutti_buffers::MaxBlock;
use tutti_clap::{Active, Entry, EventCapacity, Host, Inactive, Plugin, Processor, TrackInfo};
use tutti_clap_test_plugin::Record;
use tutti_rt_main_thread::MainThreadMarker;
use tutti_units::SampleRate;
use tutti_units::Samples;

static NEXT: AtomicU32 = AtomicU32::new(0);

/// The test plugin's library, copied to a path of its own and loaded a second time by the test, so the
/// test reads the plugin's records from the very image the host loaded.
pub(crate) struct Lib {
    pub(crate) path: PathBuf,
    dir: PathBuf,
    library: Library,
}

/// The newest modification time under `path`, files only.
fn newest_source(path: &std::path::Path) -> std::time::SystemTime {
    let mut newest = std::time::UNIX_EPOCH;
    for entry in std::fs::read_dir(path).expect("read the test plugin's sources") {
        let path = entry.expect("a directory entry").path();
        let modified = if path.is_dir() {
            newest_source(&path)
        } else {
            std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .expect("a source's modification time")
        };
        newest = newest.max(modified);
    }
    newest
}

/// The built library, which must be newer than every source of the test plugin: a library older than its
/// sources is an image of some earlier commit, and the tests would run against that.
fn built_library() -> PathBuf {
    let library = find_built_library();
    let plugin = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testing/tutti-clap-test-plugin");
    let built = std::fs::metadata(&library)
        .and_then(|m| m.modified())
        .expect("the library's modification time");
    let sources =
        newest_source(&plugin.join("src")).max(newest_source_file(&plugin.join("Cargo.toml")));
    assert!(
        built >= sources,
        "{} is older than the test plugin's sources: rebuild it with `cargo build -p tutti-clap-test-plugin --all-features`",
        library.display()
    );
    library
}

fn newest_source_file(path: &std::path::Path) -> std::time::SystemTime {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .expect("a source's modification time")
}

fn find_built_library() -> PathBuf {
    let exe = std::env::current_exe().expect("the test executable's path");
    let name = format!(
        "{}tutti_clap_test_plugin{}",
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
                "{name} is not above {}: build the workspace (`cargo build -p tutti-clap-test-plugin`) before the tests",
                exe.display()
            )
        })
}

impl Lib {
    /// A copy named `name` (the plugin refuses `init` when the name holds `refuse-init`, and lists a third
    /// descriptor whose name is not UTF-8 when it holds `bad-name`).
    pub(crate) fn named(name: &str) -> Lib {
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "tutti-clap-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("a temp directory");
        let path = dir.join(format!("{name}{}", std::env::consts::DLL_SUFFIX));
        std::fs::copy(built_library(), &path).expect("copy the test plugin");
        Self::load(dir, path)
    }

    /// A copy whose bytes `patch` rewrites, beside the plain copy; the returned `Lib` owns the directory and
    /// removes both when dropped.
    pub(crate) fn patched(name: &str, patch: impl FnOnce(&mut Vec<u8>)) -> (Lib, PathBuf) {
        let lib = Lib::named(name);
        let mut bytes = std::fs::read(&lib.path).expect("read the copy");
        patch(&mut bytes);
        let path = lib
            .dir
            .join(format!("patched{}", std::env::consts::DLL_SUFFIX));
        std::fs::write(&path, bytes).expect("write the patched copy");
        // macOS kills a process that loads a library whose bytes no longer match its signature.
        if cfg!(target_os = "macos") {
            let signed = std::process::Command::new("codesign")
                .args(["--force", "--sign", "-"])
                .arg(&path)
                .output()
                .expect("run codesign");
            assert!(signed.status.success(), "{signed:?}");
        }
        (lib, path)
    }

    pub(crate) fn plain() -> Lib {
        Self::named("plain")
    }

    fn load(dir: PathBuf, path: PathBuf) -> Lib {
        // SAFETY: loading the test plugin, whose initializers do nothing.
        let library = unsafe { Library::new(&path) }.expect("load the copy");
        Lib { path, dir, library }
    }

    /// What the plugin recorded since the last call, oldest first.
    pub(crate) fn records(&self) -> Vec<Record> {
        // SAFETY: the symbol is the plugin's `tutti_test_take_record`.
        let take = unsafe {
            *self
                .library
                .get::<unsafe extern "C" fn(*mut Record) -> bool>(b"tutti_test_take_record\0")
                .expect("tutti_test_take_record")
        };
        let mut all = Vec::new();
        let mut r = Record::default();
        // SAFETY: `r` is a writable `Record`.
        while unsafe { take(&raw mut r) } {
            all.push(r);
        }
        all
    }

    /// The records of one kind.
    pub(crate) fn of_kind(&self, kind: u32) -> Vec<Record> {
        self.records()
            .into_iter()
            .filter(|r| r.kind == kind)
            .collect()
    }

    /// The path the plugin's `init` was last given.
    pub(crate) fn init_path(&self) -> Vec<u8> {
        // SAFETY: the symbol is the plugin's `tutti_test_init_path`.
        let read = unsafe {
            *self
                .library
                .get::<unsafe extern "C" fn(*mut u8, usize) -> usize>(b"tutti_test_init_path\0")
                .expect("tutti_test_init_path")
        };
        let mut buf = vec![0u8; 4096];
        // SAFETY: `buf` is writable for the 4096 bytes given.
        let n = unsafe { read(buf.as_mut_ptr(), buf.len()) };
        buf.truncate(n);
        buf
    }

    /// How often the entry's `init` and `deinit` ran.
    pub(crate) fn counts(&self) -> (u32, u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_counts`.
        let counts = unsafe {
            *self
                .library
                .get::<unsafe extern "C" fn(*mut u32, *mut u32)>(b"tutti_test_counts\0")
                .expect("tutti_test_counts")
        };
        let (mut i, mut d) = (0, 0);
        // SAFETY: both are writable `u32`s.
        unsafe { counts(&raw mut i, &raw mut d) };
        (i, d)
    }

    pub(crate) fn set_mode(&self, mode: u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_mode`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32)>(b"tutti_test_set_mode\0")
                .expect("tutti_test_set_mode"))(mode);
        }
    }

    pub(crate) fn set_status(&self, status: i32) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_status`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(i32)>(b"tutti_test_set_status\0")
                .expect("tutti_test_set_status"))(status);
        }
    }

    pub(crate) fn set_fail_activate(&self, fail: bool) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_fail_activate`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(bool)>(b"tutti_test_set_fail_activate\0")
                .expect("tutti_test_set_fail_activate"))(fail);
        }
    }

    pub(crate) fn set_fail_start(&self, fail: bool) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_fail_start`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(bool)>(b"tutti_test_set_fail_start\0")
                .expect("tutti_test_set_fail_start"))(fail);
        }
    }

    /// Chooses the extensions the plugin exposes (`ext` bits) and which of them only under their compat id.
    pub(crate) fn set_exts(&self, present: u32, compat_only: u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_exts`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32, u32)>(b"tutti_test_set_exts\0")
                .expect("tutti_test_set_exts"))(present, compat_only);
        }
    }

    /// Chooses the preset discovery factory ids the plugin answers (`discovery::FACTORY_*` bits) and which
    /// rules its providers break (`discovery::fault` bits).
    pub(crate) fn set_discovery(&self, ids: u32, faults: u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_discovery`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32, u32)>(b"tutti_test_set_discovery\0")
                .expect("tutti_test_set_discovery"))(ids, faults);
        }
    }

    /// Makes every count of a list the plugin gives answer `count`.
    pub(crate) fn set_count(&self, count: u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_count`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32)>(b"tutti_test_set_count\0")
                .expect("tutti_test_set_count"))(count);
        }
    }

    /// Chooses which of the plugin's answers break a rule (`fault` bits).
    pub(crate) fn set_fault(&self, bits: u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_fault`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32)>(b"tutti_test_set_fault\0")
                .expect("tutti_test_set_fault"))(bits);
        }
    }

    /// While on, every fixed-size text the plugin writes fills its whole array and has no NUL.
    pub(crate) fn set_unterminated_names(&self, on: bool) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_unterminated_names`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(bool)>(b"tutti_test_set_unterminated_names\0")
                .expect("tutti_test_set_unterminated_names"))(on);
        }
    }

    /// The channel count every audio port declares, and the `in_place_pair` the effect's input declares
    /// (`u64::MAX`: its output's id).
    pub(crate) fn set_port_shape(&self, channels: u32, input_pair: u64) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_port_shape`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32, u64)>(b"tutti_test_set_port_shape\0")
                .expect("tutti_test_set_port_shape"))(channels, input_pair);
        }
    }

    /// The port type every audio port declares: 0 stereo (the default), 1 mono, 2 surround, 3 ambisonic, 4 none.
    pub(crate) fn set_port_type(&self, port_type: u32) {
        self.call_u32(b"tutti_test_set_port_type\0", port_type);
    }

    /// Which answers of the plugin's audio-ports extension break a rule (`ports_fault` bits).
    pub(crate) fn set_ports_fault(&self, bits: u32) {
        self.call_u32(b"tutti_test_set_ports_fault\0", bits);
    }

    /// Which identities the plugin breaks (`ids_fault` bits).
    pub(crate) fn set_ids_fault(&self, bits: u32) {
        self.call_u32(b"tutti_test_set_ids_fault\0", bits);
    }

    /// What the plugin logs: the severity `mode::LOG_IN_PROCESS` uses and the message kind (0 text, 1 null, 2
    /// not UTF-8).
    pub(crate) fn set_log(&self, severity: i32, kind: u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_log`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(i32, u32)>(b"tutti_test_set_log\0")
                .expect("tutti_test_set_log"))(severity, kind);
        }
    }

    /// The gate of `mode::BLOCK`: 0 closes it, 1 waits for `process` to enter, 2 releases it.
    pub(crate) fn gate(&self, operation: u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_gate`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32)>(b"tutti_test_gate\0")
                .expect("tutti_test_gate"))(operation);
        }
    }

    /// Sets the bytes the plugin's `save` writes.
    pub(crate) fn set_state(&self, bytes: &[u8]) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_state`; the slice is readable for its length.
        unsafe {
            (*self
                .library
                .get::<unsafe extern "C" fn(*const u8, usize)>(b"tutti_test_set_state\0")
                .expect("tutti_test_set_state"))(bytes.as_ptr(), bytes.len());
        }
    }

    /// What the plugin's last `load` read.
    pub(crate) fn loaded_state(&self) -> Vec<u8> {
        // SAFETY: the symbol is the plugin's `tutti_test_loaded_state`; it writes at most `capacity` bytes.
        let read = unsafe {
            *self
                .library
                .get::<unsafe extern "C" fn(*mut u8, usize) -> usize>(b"tutti_test_loaded_state\0")
                .expect("tutti_test_loaded_state")
        };
        // SAFETY: a null buffer of capacity 0 is never written; it asks for the length.
        let len = unsafe { read(std::ptr::NonNull::dangling().as_ptr(), 0) };
        let mut bytes = vec![0; len];
        // SAFETY: `bytes` is writable for `len` bytes.
        unsafe { read(bytes.as_mut_ptr(), len) };
        bytes
    }

    /// Sets how many bytes the plugin offers per `write` and asks per `read`.
    pub(crate) fn set_state_chunks(&self, save: usize, load: usize) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_state_chunks`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(usize, usize)>(b"tutti_test_set_state_chunks\0")
                .expect("tutti_test_set_state_chunks"))(save, load);
        }
    }

    /// Sets what the plugin's `latency.get` and `tail.get` answer.
    pub(crate) fn set_latency_tail(&self, latency: u32, tail: u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_latency_tail`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32, u32)>(b"tutti_test_set_latency_tail\0")
                .expect("tutti_test_set_latency_tail"))(latency, tail);
        }
    }

    /// Calls the plugin's exported `name`, which takes one `u32`.
    pub(crate) fn call_u32(&self, name: &[u8], value: u32) {
        // SAFETY: the symbol is one of the plugin's `tutti_test_set_draft_*` functions of one `u32`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32)>(name)
                .expect("a test symbol"))(value)
        }
    }

    /// The draft extensions the plugin exposes (bits of `drafts::ext`).
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn set_draft_exts(&self, bits: u32) {
        self.call_u32(b"tutti_test_set_draft_exts\0", bits);
    }

    /// The draft behaviour of the plugin (bits of `drafts::mode`).
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn set_draft_mode(&self, bits: u32) {
        self.call_u32(b"tutti_test_set_draft_mode\0", bits);
    }

    /// The answers of the plugin that break a rule (bits of `drafts::fault`).
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn set_draft_fault(&self, bits: u32) {
        self.call_u32(b"tutti_test_set_draft_fault\0", bits);
    }

    /// Draft argument `which` of the plugin.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn set_draft_arg(&self, which: u32, value: i64) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_draft_arg`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32, i64)>(b"tutti_test_set_draft_arg\0")
                .expect("tutti_test_set_draft_arg"))(which, value)
        }
    }

    /// Makes the plugin's `gui.destroy` call `hook` (or nothing) on the thread that destroys the gui.
    pub(crate) fn set_destroy_hook(&self, hook: Option<extern "C" fn()>) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_destroy_hook`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(Option<extern "C" fn()>)>(b"tutti_test_set_destroy_hook\0")
                .expect("tutti_test_set_destroy_hook"))(hook)
        }
    }

    /// Makes instance `serial` call the host on the calling thread.
    pub(crate) fn host_call(&self, serial: u32, operation: u32, arg: i64) -> i64 {
        // SAFETY: the symbol is the plugin's `tutti_test_host_call`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32, u32, i64) -> i64>(b"tutti_test_host_call\0")
                .expect("tutti_test_host_call"))(serial, operation, arg)
        }
    }

    /// Makes instance 1 call the host from a thread of its own, and returns the answer.
    pub(crate) fn host_call_elsewhere(&self, operation: u32, arg: i64) -> i64 {
        std::thread::scope(|s| {
            s.spawn(|| self.host_call(1, operation, arg))
                .join()
                .unwrap()
        })
    }

    /// The plugin's `tutti_test_host_call`, for a host trait that must call the plugin while it runs. It is
    /// valid while this `Lib` lives.
    pub(crate) fn host_call_fn(&self) -> extern "C" fn(u32, u32, i64) -> i64 {
        // SAFETY: the symbol is the plugin's `tutti_test_host_call`.
        unsafe {
            *self
                .library
                .get::<extern "C" fn(u32, u32, i64) -> i64>(b"tutti_test_host_call\0")
                .expect("tutti_test_host_call")
        }
    }

    /// How often a gui call ran in the plugin: 0 `destroy`, 1 `set_parent`, 2 `set_transient`; valid while
    /// this `Lib` lives.
    pub(crate) fn gui_count_fn(&self) -> extern "C" fn(u32) -> u32 {
        // SAFETY: the symbol is the plugin's `tutti_test_gui_count`.
        unsafe {
            *self
                .library
                .get::<extern "C" fn(u32) -> u32>(b"tutti_test_gui_count\0")
                .expect("tutti_test_gui_count")
        }
    }

    /// How many times task `index` ran in the plugin.
    pub(crate) fn exec_runs(&self, index: u32) -> u32 {
        // SAFETY: the symbol is the plugin's `tutti_test_exec_runs`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32) -> u32>(b"tutti_test_exec_runs\0")
                .expect("tutti_test_exec_runs"))(index)
        }
    }

    /// What `request_exec` answered the plugin: 0 from `process`, 1 from inside a task.
    pub(crate) fn exec_answer(&self, which: u32) -> i32 {
        // SAFETY: the symbol is the plugin's `tutti_test_exec_answer`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32) -> i32>(b"tutti_test_exec_answer\0")
                .expect("tutti_test_exec_answer"))(which)
        }
    }

    /// Sets how many tasks the plugin asks for, and forgets what ran.
    pub(crate) fn set_exec_tasks(&self, tasks: u32) {
        // SAFETY: the symbol is the plugin's `tutti_test_set_exec_tasks`.
        unsafe {
            (*self
                .library
                .get::<extern "C" fn(u32)>(b"tutti_test_set_exec_tasks\0")
                .expect("tutti_test_set_exec_tasks"))(tasks);
        }
    }

    pub(crate) fn entry(&self) -> Entry {
        Entry::open(&self.path).expect("open the test plugin")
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
    Host::new(marker(), "tests", "0.0.1")
        .and_then(|host| host.with_vendor("tutti"))
        .expect("a host")
}

pub(crate) fn make(entry: &Entry, id: &str) -> Plugin<Inactive> {
    entry
        .plugin_factory()
        .expect("a plugin factory")
        .create_plugin(&host(), id)
        .expect("create the plugin")
}

/// A plugin made with `host`, optionally with track info.
pub(crate) fn make_with(
    lib: &Lib,
    host: &Host,
    id: &str,
    track_info: Option<TrackInfo>,
) -> Plugin<Inactive> {
    let entry = lib.entry();
    let factory = entry.plugin_factory().expect("a plugin factory");
    match track_info {
        Some(info) => factory.create_plugin_with_track_info(host, id, info),
        None => factory.create_plugin(host, id),
    }
    .expect("create the plugin")
}

pub(crate) const INSTRUMENT: &str = "tutti.test.instrument";
pub(crate) const EFFECT: &str = "tutti.test.effect";
pub(crate) const FRAMES: usize = 64;

pub(crate) fn capacity() -> EventCapacity {
    EventCapacity::new(16, 256)
}

pub(crate) fn activate(plugin: Plugin<Inactive>) -> (Plugin<Active>, Processor) {
    activate_for::<f32>(plugin)
}

/// As [`activate`], for blocks of `F`.
pub(crate) fn activate_for<F: Float>(plugin: Plugin<Inactive>) -> (Plugin<Active>, Processor) {
    plugin
        .activate::<F>(
            SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            MaxBlock::new(Samples::new(FRAMES)).unwrap(),
            capacity(),
        )
        .expect("activate")
}

/// A thread that holds a processor's audio-thread role until it is released: another thread than the
/// plugin's own, which is the only kind that can hold the role while the plugin is used.
pub(crate) struct Holder {
    release: std::sync::mpsc::Sender<()>,
    thread: std::thread::JoinHandle<Processor>,
}

impl Holder {
    /// Moves `processor` to a new thread that enters and waits; returns once the role is held.
    pub(crate) fn hold(mut processor: Processor) -> Self {
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let audio = processor.enter().unwrap();
            held_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            drop(audio);
            processor
        });
        held_rx.recv().unwrap();
        Self { release, thread }
    }

    /// Lets go of the role and gives the processor back.
    pub(crate) fn release(self) -> Processor {
        self.release.send(()).unwrap();
        self.thread.join().unwrap()
    }
}
