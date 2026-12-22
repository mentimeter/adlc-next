#[test]
fn fallback_does_not_claim_retroactive_without_saved_signals() {
    let listed = adlc_review::reviewers::by_signal();
    assert_eq!(listed, ["correctness", "security", "spec-diff", "tests"]);
    let settings = adlc_review::config::parse(&serde_json::json!({})).unwrap();
    let choices =
        adlc_review::choose::by_rules(&[], &listed, &[], &[], &settings, &settings).unwrap();
    let spec = choices
        .iter()
        .find(|choice| choice.reviewer == "spec-diff")
        .unwrap();
    assert!(matches!(
        spec.reasons.as_slice(),
        [adlc_review::choose::Reason::Listed]
    ));
}
