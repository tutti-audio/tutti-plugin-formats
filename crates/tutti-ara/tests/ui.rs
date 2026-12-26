//! What the types make unwritable. Each case pins the error code, so a case that starts failing for another
//! reason fails the test.

#[test]
fn unwritable_programs_do_not_compile() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/ui/model_change_outside_an_edit_cycle.rs");
    cases.compile_fail("tests/ui/second_edit_cycle.rs");
    cases.compile_fail("tests/ui/controller_is_not_send.rs");
    cases.compile_fail("tests/ui/content_reader_is_not_send.rs");
    cases.compile_fail("tests/ui/edit_outlives_close.rs");
    cases.compile_fail("tests/ui/content_reader_excludes_other_calls.rs");
}
