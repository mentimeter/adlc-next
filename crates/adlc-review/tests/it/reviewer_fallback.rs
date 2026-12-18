#[test]
fn fallback_does_not_claim_retroactive_without_saved_signals() {
    assert_eq!(
        adlc_review::reviewers::by_signal(),
        ["correctness", "security", "tests"]
    );
}
