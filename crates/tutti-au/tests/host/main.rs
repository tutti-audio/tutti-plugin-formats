//! The binding against real units: the test plugin's, registered in this process, and Apple's own version 2 units.
//!
//! The tests run on the program's main thread, as an app's calls do, which libtest does not give a test. Apple's
//! version 2 wrapper crashes at times when a unit is released on another.

#[cfg(target_os = "macos")]
mod macos;

fn main() {
    let mut arguments = libtest_mimic::Arguments::from_args();
    // One thread is the main one.
    arguments.test_threads = Some(1);
    #[cfg(target_os = "macos")]
    let trials = macos::trials();
    #[cfg(not(target_os = "macos"))]
    let trials = Vec::new();
    libtest_mimic::run(&arguments, trials).exit();
}
