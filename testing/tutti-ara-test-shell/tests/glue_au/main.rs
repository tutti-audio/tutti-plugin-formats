//! `tutti_ara::au` against the Audio Unit shell: the factory, the bind and the playback
//! renderer, with the C99 plug-in behind it logging what the binding sent.
//!
//! The tests run on the program's main thread, which a unit wants and libtest does not give a test.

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
