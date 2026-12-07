#[test]
fn embedded_reviewer_data_parses_once_with_valid_ids_and_signals() {
    let specs = adlc_signals::reviewers::parse(include_str!("../../reviewers.json")).unwrap();
    assert_eq!(
        specs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        [
            "accessibility",
            "contract",
            "correctness",
            "security",
            "spec-diff",
            "tests"
        ]
    );
    assert!(std::ptr::eq(
        adlc_signals::reviewers::all(),
        adlc_signals::reviewers::all()
    ));
    for invalid in [
        r#"[{"id":"bad id","signals":["behavior-change"],"prompt":"a.md"}]"#,
        r#"[{"id":"valid","signals":["unknown"],"prompt":"a.md"}]"#,
    ] {
        assert!(adlc_signals::reviewers::parse(invalid).is_err());
    }
}
