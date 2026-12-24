//! Views, on the program's main thread.

#[cfg(target_os = "macos")]
#[path = "../host/support.rs"]
#[expect(dead_code, reason = "the other tests use the rest")]
mod support;
#[cfg(target_os = "macos")]
mod view;

fn main() {
    let mut arguments = libtest_mimic::Arguments::from_args();
    // One thread is the main one.
    arguments.test_threads = Some(1);
    let mut trials = Vec::new();
    #[cfg(target_os = "macos")]
    trials.extend(view::trials());
    libtest_mimic::run(&arguments, std::mem::take(&mut trials)).exit();
}
