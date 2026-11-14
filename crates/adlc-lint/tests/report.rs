mod support;
use adlc_lint::{Limits, Linter};
use serde_json::json;
use support::*;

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
        "../schema/adlc.lint-report-1.schema.json"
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
