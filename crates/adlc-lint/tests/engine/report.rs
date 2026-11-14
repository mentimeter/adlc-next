use super::support::*;
use adlc_lint::{Limits, Linter};
use serde_json::json;

#[test]
fn sorted_json_and_passes() {
    let mut linter = Linter::load(vec![doc(
        vec![
            rule(json!({"id":"z-rule","pattern":"hit","listed":true})),
            rule(json!({"id":"a-rule","pattern":"hit","severity":"advice"})),
        ],
        false,
    )])
    .unwrap();
    let mut z = input("hit\nhit");
    z.path = "z".into();
    let mut a = input("hit");
    a.path = "a".into();
    let report = linter.lint(&[z, a], &linter.ids(), &Limits::default());
    let keys: Vec<_> = report
        .findings
        .iter()
        .map(|f| (f.path.as_str(), f.line, f.rule.as_str()))
        .collect();
    assert_eq!(
        keys,
        vec![
            ("a", 1, "a-rule"),
            ("a", 1, "z-rule"),
            ("z", 1, "a-rule"),
            ("z", 1, "z-rule"),
            ("z", 2, "a-rule"),
            ("z", 2, "z-rule")
        ]
    );
    assert!(!report.passes());
    assert_eq!(report.listed.len(), 3);
    let schema = adlc_ticket::schema::Schema::parse(include_str!(
        "../../schema/adlc.lint-report-1.schema.json"
    ))
    .unwrap();
    assert!(schema.validate(&report.to_json()).is_empty());
    assert!(
        run(
            vec![rule(json!({"pattern":"hit","severity":"advice"}))],
            "hit",
            false
        )
        .passes()
    );
    assert!(run(vec![], "hit", false).passes());
}

#[test]
fn distinct_severities_and_messages_survive_deduplication() {
    let documents = [
        ("error", "First sample message."),
        ("advice", "First sample message."),
        ("error", "Second sample message."),
        ("error", "First sample message."),
    ]
    .into_iter()
    .map(|(severity, message)| {
        doc(
            vec![rule(json!({
                "pattern":"hit", "severity":severity, "message":message,
            }))],
            false,
        )
    })
    .collect();
    let report = lint(documents, input("hit"), &Limits::default());
    assert_eq!(report.findings.len(), 3, "{:?}", report.findings);
    assert_eq!(
        report
            .findings
            .iter()
            .filter(|f| f.severity == adlc_lint::Severity::Error)
            .count(),
        2
    );
    assert_eq!(
        report
            .findings
            .iter()
            .filter(|f| f.message == "First sample message.")
            .count(),
        2
    );
}

#[test]
fn repeated_listed_findings_are_deduplicated() {
    let document = doc(vec![rule(json!({"pattern":"hit", "listed":true}))], false);
    let report = lint(
        vec![document.clone(), document],
        input("hit"),
        &Limits::default(),
    );
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.listed.len(), 1);
    assert_eq!(report.listed[0].rule, "sample");
}
