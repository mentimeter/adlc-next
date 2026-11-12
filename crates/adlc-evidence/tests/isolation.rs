#[path = "support/repo.rs"]
mod fixtures;

#[test]
fn isolated_rejects_a_missing_test_name() {
    let result = std::panic::catch_unwind(|| fixtures::isolated("nonexistent-signing-test"));
    assert!(
        result.is_err(),
        "an isolated child that ran zero tests must fail"
    );
}
