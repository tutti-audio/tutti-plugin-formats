//! The claims of the module guide (`tutti_vst3::module`) that no other test pins.

#[cfg(unix)]
use tutti_vst3::ErrorKind;
use tutti_vst3::module::Module;

use crate::fixture::{Lib, marker};

#[test]
fn a_module_is_send_and_sync() {
    fn needs<T: Send + Sync>() {}
    needs::<Module>();
}

/// The exit hook runs on the main thread: a last holder that drops elsewhere leaves the library loaded until the
/// next main-thread call that holds a marker.
#[test]
fn the_last_holder_dropping_off_the_main_thread_leaves_the_exit_to_the_next_main_thread_call() {
    let lib = Lib::new();
    let module = lib.open();
    std::thread::spawn(move || drop(module)).join().unwrap();
    assert_eq!(
        lib.counts().module_exit,
        0,
        "the exit hook waits for the main thread"
    );
    let other = Lib::tagged("docs-module-other-");
    let other_module = other.open();
    let _ = other_module.factory(marker());
    assert_eq!(
        lib.counts().module_exit,
        1,
        "a main-thread call of another module finished the exit"
    );
}

/// A path that is a directory is a bundle, and a bundle with no file name has no binary to name.
#[cfg(unix)]
#[test]
fn a_directory_that_names_no_bundle_is_invalid_input_of_open() {
    use crate::fixture::call_of;
    let error = Module::open(marker(), "/").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(call_of(&error), "open the module");
}

/// A path with a NUL cannot name a file: it is `Io`, as a path that does not exist is.
#[cfg(unix)]
#[test]
fn a_path_with_a_nul_is_io_of_open() {
    use std::ffi::OsStr;

    use crate::fixture::call_of;
    use std::os::unix::ffi::OsStrExt;
    let path = std::path::Path::new(OsStr::from_bytes(b"/nonexistent/with\0nul.so"));
    let error = Module::open(marker(), path).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(call_of(&error), "open the module");
}
