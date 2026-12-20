//! What the types make unwritable in the role views. Each case pins the error code, so a case that starts
//! failing for another reason fails the test.

#[test]
fn unwritable_programs_do_not_compile() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/clap_activate_under_a_playback_renderer.rs");
    cases.compile_fail("tests/ui/vst3_configure_under_a_playback_renderer.rs");
    cases.compile_fail("tests/ui/a_view_excludes_the_bound.rs");
    cases.compile_fail("tests/ui/bound_is_not_send.rs");
    cases.compile_fail("tests/ui/a_bound_belongs_to_its_format.rs");
}
