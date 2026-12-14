#[test]
fn effects_are_reachable_only_through_the_gate() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
