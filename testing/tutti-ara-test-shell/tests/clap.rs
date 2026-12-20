//! The CLAP shell, opened by `tutti-clap` and read through a second handle on the same image.
#![allow(unsafe_code, reason = "calls the library's C doors")]

use std::ffi::{CStr, c_char};
use std::path::PathBuf;

use libloading::Library;
use tutti_ara_sys::{
    ARAFactory, CLAP_EXT_ARA_FACTORY, CLAP_EXT_ARA_FACTORY_COMPAT, CLAP_EXT_ARA_PLUGINEXTENSION,
    CLAP_EXT_ARA_PLUGINEXTENSION_COMPAT, clap_ara_factory, clap_ara_plugin_extension,
    clap_plugin_t,
};
use tutti_clap::entry::Entry;
use tutti_clap::host::Host;
use tutti_clap::plugin::{Inactive, Plugin};
use tutti_rt_main_thread::MainThreadMarker;

const PLUGIN_ID: &str = "org.example.ara-test.clap";
const FACTORY_ID: &str = "org.example.ara-test.factory.v1";

/// A private copy of the built shell, loaded once for the test's door calls.
struct Image {
    dir: PathBuf,
    path: PathBuf,
    lib: Library,
}

impl Image {
    fn new() -> Image {
        let exe = std::env::current_exe().expect("the test executable");
        let name = format!(
            "{}tutti_ara_test_shell{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        );
        let built = exe
            .ancestors()
            .skip(1)
            .map(|dir| dir.join(&name))
            .find(|p| p.is_file())
            .unwrap_or_else(|| panic!("{name} not found: `cargo build -p tutti-ara-test-shell`"));
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("tutti-ara-clap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let path = dir.join(&name);
        std::fs::copy(built, &path).expect("copy the shell");
        // SAFETY: loading the shell, whose initializers do nothing.
        let lib = unsafe { Library::new(&path) }.expect("load the copy");
        let image = Image { dir, path, lib };
        // SAFETY: `ara_shell_reset` takes nothing.
        unsafe {
            (*image
                .lib
                .get::<unsafe extern "C" fn()>(b"ara_shell_reset\0")
                .expect("ara_shell_reset"))();
        }
        image
    }

    fn set(&self, name: &[u8], value: i32) {
        // SAFETY: the `ara_shell_set_*` doors take one `i32`.
        unsafe {
            (*self
                .lib
                .get::<unsafe extern "C" fn(i32)>(name)
                .expect("a door"))(value)
        };
    }

    fn log(&self) -> Vec<String> {
        // SAFETY: `ara_shell_log_len` and `ara_shell_log_line` read the plug-in's log; each line is
        // NUL-terminated and valid until the log changes.
        unsafe {
            let len = *self
                .lib
                .get::<unsafe extern "C" fn() -> usize>(b"ara_shell_log_len\0")
                .expect("ara_shell_log_len");
            let line = *self
                .lib
                .get::<unsafe extern "C" fn(usize) -> *const c_char>(b"ara_shell_log_line\0")
                .expect("ara_shell_log_line");
            (0..len())
                .map(|i| CStr::from_ptr(line(i)).to_string_lossy().into_owned())
                .collect()
        }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn make(entry: &Entry) -> Plugin<Inactive> {
    // SAFETY: a test is the host's main thread.
    let main = unsafe { MainThreadMarker::new_unchecked() };
    let host = Host::new(main, "tests", "0.0.1").expect("a host");
    entry
        .plugin_factory()
        .expect("a plugin factory")
        .create_plugin(&host, PLUGIN_ID, None)
        .expect("create the plugin")
}

/// What the entry's `clap_ara_factory` for `id` says: its count, factory 0's `factoryID` and plug-in 0's id.
fn ara_factory(entry: &Entry, id: &CStr) -> Option<(u32, String, String)> {
    let raw = entry.raw_factory(id)?;
    let f = raw.as_ptr().cast::<clap_ara_factory>();
    // SAFETY: the pointer is the shell's `clap_ara_factory`, valid while the entry lives.
    unsafe {
        let count = ((*f).get_factory_count.unwrap())(f);
        let ara = ((*f).get_ara_factory.unwrap())(f, 0);
        let pid = ((*f).get_plugin_id.unwrap())(f, 0);
        Some((
            count,
            CStr::from_ptr((*ara).factoryID)
                .to_str()
                .unwrap()
                .to_owned(),
            CStr::from_ptr(pid).to_str().unwrap().to_owned(),
        ))
    }
}

#[test]
fn plugin_factory_lists_the_ara_plugin() {
    let image = Image::new();
    let entry = Entry::open(&image.path).expect("open");
    let descriptors: Vec<_> = entry
        .plugin_factory()
        .expect("a plugin factory")
        .descriptors()
        .map(|d| d.expect("a descriptor"))
        .collect();
    assert_eq!(descriptors.len(), 1);
    assert_eq!(descriptors[0].id, PLUGIN_ID);
    assert_eq!(descriptors[0].name, "Test Plug-In");
    assert_eq!(descriptors[0].features, ["audio-effect", "ara:supported"]);
}

#[test]
fn ara_factory_answers_both_ids() {
    let image = Image::new();
    let entry = Entry::open(&image.path).expect("open");
    let expect = Some((1, FACTORY_ID.to_owned(), PLUGIN_ID.to_owned()));
    assert_eq!(ara_factory(&entry, CLAP_EXT_ARA_FACTORY), expect);
    assert_eq!(ara_factory(&entry, CLAP_EXT_ARA_FACTORY_COMPAT), expect);
}

#[test]
fn ara_factory_final_only() {
    let image = Image::new();
    image.set(b"ara_shell_set_clap_ids\0", 1);
    let entry = Entry::open(&image.path).expect("open");
    assert!(ara_factory(&entry, CLAP_EXT_ARA_FACTORY).is_some());
    assert!(ara_factory(&entry, CLAP_EXT_ARA_FACTORY_COMPAT).is_none());
}

#[test]
fn ara_factory_compat_only() {
    let image = Image::new();
    image.set(b"ara_shell_set_clap_ids\0", 2);
    let entry = Entry::open(&image.path).expect("open");
    assert!(ara_factory(&entry, CLAP_EXT_ARA_FACTORY).is_none());
    assert!(ara_factory(&entry, CLAP_EXT_ARA_FACTORY_COMPAT).is_some());
    let mut plugin = make(&entry);
    assert!(plugin.raw_extension(CLAP_EXT_ARA_PLUGINEXTENSION).is_none());
    assert!(
        plugin
            .raw_extension(CLAP_EXT_ARA_PLUGINEXTENSION_COMPAT)
            .is_some()
    );
}

#[test]
fn ara_none() {
    let image = Image::new();
    image.set(b"ara_shell_set_clap_ids\0", 3);
    let entry = Entry::open(&image.path).expect("open");
    assert!(ara_factory(&entry, CLAP_EXT_ARA_FACTORY).is_none());
    assert!(ara_factory(&entry, CLAP_EXT_ARA_FACTORY_COMPAT).is_none());
    let mut plugin = make(&entry);
    assert!(plugin.raw_extension(CLAP_EXT_ARA_PLUGINEXTENSION).is_none());
    assert!(
        plugin
            .raw_extension(CLAP_EXT_ARA_PLUGINEXTENSION_COMPAT)
            .is_none()
    );
}

#[test]
fn extension_binds_and_can_mismatch_the_factory() {
    let image = Image::new();
    let entry = Entry::open(&image.path).expect("open");
    let mut plugin = make(&entry);
    let ext = plugin
        .raw_extension(CLAP_EXT_ARA_PLUGINEXTENSION)
        .expect("the ARA extension")
        .as_ptr()
        .cast::<clap_ara_plugin_extension>();
    let none = std::ptr::null::<clap_plugin_t>();
    let factory_id = || {
        // SAFETY: the extension is the shell's table, valid while the plug-in lives; the shell ignores the
        // plug-in pointer.
        unsafe {
            let factory: *const ARAFactory = ((*ext).get_factory.unwrap())(none);
            CStr::from_ptr((*factory).factoryID)
                .to_str()
                .unwrap()
                .to_owned()
        }
    };
    assert_eq!(factory_id(), FACTORY_ID);
    // SAFETY: as above; the controller ref is an opaque number the C plug-in only records.
    let instance = unsafe { ((*ext).bind_to_document_controller.unwrap())(none, 0xD0C as _, 7, 1) };
    assert!(!instance.is_null());
    let log = image.log();
    assert!(
        log.iter()
            .any(|l| l.contains("bind controller=0xd0c known=7 assigned=1")),
        "{log:?}"
    );
    image.set(b"ara_shell_set_factory_mismatch\0", 1);
    assert_eq!(factory_id(), "org.example.ara-test.factory.other");
}

#[test]
fn destroy_and_deinit_are_noted() {
    let image = Image::new();
    let entry = Entry::open(&image.path).expect("open");
    let plugin = make(&entry);
    let (active, processor) = plugin
        .activate(
            tutti_clap::tutti_units::SampleRate::new(48_000.0).unwrap(),
            tutti_clap::tutti_units::Samples::new(1),
            tutti_clap::tutti_buffers::MaxBlock::new(tutti_clap::tutti_units::Samples::new(64))
                .unwrap(),
            tutti_clap::events::EventCapacity::new(16, 256),
        )
        .expect("activate");
    drop(processor);
    drop(active);
    let noted = |log: &[String], text: &str| log.iter().position(|l| l.contains(text));
    let log = image.log();
    assert!(noted(&log, "clap plugin destroyed").is_some(), "{log:?}");
    assert!(noted(&log, "clap entry deinit").is_none(), "{log:?}");
    drop(entry);
    let log = image.log();
    let destroyed = noted(&log, "clap plugin destroyed");
    let deinit = noted(&log, "clap entry deinit");
    assert!(destroyed.is_some() && deinit > destroyed, "{log:?}");
}
