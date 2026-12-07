#[test]
fn test_first_does_not_write_plan_files() {
    for pattern in adlc_packs::steps::may_write_test_first() {
        assert!(!pattern.contains(".adlc/changes"), "{pattern}");
        assert!(!adlc_paths::glob::matches(
            pattern,
            ".adlc/changes/T-x/ticket.json"
        ));
    }
}
