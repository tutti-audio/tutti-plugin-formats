//! The borrow of `Plugin::enter_on_main_thread` is checked by rustc: each program under `tests/ui` fails to compile
//! with E0505 (a move out of the plugin while the `AudioThread` borrows it), pinned by its `.stderr`.

#[test]
fn the_audio_thread_keeps_the_plugin_from_being_dropped_closed_deactivated_or_moved_by_name() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/*.rs");
}

/// A raw interface borrows what it came from (the plugin, or the factory and so the module): each program
/// under `tests/ui_raw` fails to compile with E0505 (a move out of the owner while the interface lives),
/// pinned by its `.stderr`.
#[test]
fn a_raw_interface_cannot_outlive_what_it_came_from() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui_raw/*.rs");
}
