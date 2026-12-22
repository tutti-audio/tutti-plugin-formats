//! What rustc checks of the audio thread: each program under `tests/ui` fails to compile, pinned by its
//! `.stderr`. A move out of the plugin while the `AudioThread` of `Plugin::enter_on_main_thread` borrows it is
//! E0505; a block without the `Processing` of `start_processing` is E0599; `stop_processing` under one is E0499.

#[test]
fn the_audio_threads_borrows_and_the_processing_handle_are_checked() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/*.rs");
}

/// A raw interface borrows the plugin it came from: each program under `tests/ui_raw` fails to compile with
/// E0505 (a move out of the plugin while the interface lives), pinned by its `.stderr`.
#[test]
fn a_raw_interface_cannot_outlive_the_plugin_it_came_from() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui_raw/*.rs");
}
