use super::support::*;
use adlc_lint::Limits;
use serde_json::json;
use std::time::Duration;

#[test]
fn unchanged_dropped_multiline_range_kept_and_none_keeps_all() {
    let d = doc(
        vec![rule(json!({"query":"(function_item) @finding"}))],
        true,
    );
    let mut i = input("fn f() {\n  hit();\n}\nfn g() {}");
    i.changed = Some([2].into());
    assert_eq!(
        lines(&lint(vec![d.clone()], i.clone(), &Limits::default())),
        vec![1]
    );
    i.changed = Some([9].into());
    assert!(
        lint(vec![d.clone()], i.clone(), &Limits::default())
            .findings
            .is_empty()
    );
    i.changed = None;
    assert_eq!(lines(&lint(vec![d], i, &Limits::default())), vec![1, 4]);
}

#[test]
fn limits_and_non_utf8_are_visible() {
    let d = doc(vec![rule(json!({"query":"(identifier) @finding"}))], true);
    for limits in [
        Limits {
            parse: Duration::ZERO,
            ..Limits::default()
        },
        Limits {
            query: Duration::ZERO,
            ..Limits::default()
        },
    ] {
        let report = lint(vec![d.clone()], input("fn f() {}"), &limits);
        assert!(!report.passes());
        assert_eq!(report.findings[0].rule, "lint-incomplete");
    }
    let mut i = input("fn f() {\n}");
    i.changed = Some([2].into());
    let report = lint(
        vec![d.clone()],
        i,
        &Limits {
            parse: Duration::ZERO,
            ..Limits::default()
        },
    );
    assert_eq!(report.findings[0].line, 1);
    assert!(!report.passes());
    let mut i = input("");
    i.bytes = vec![255];
    assert!(!lint(vec![d], i, &Limits::default()).passes());
    let d = doc(
        vec![rule(json!({"pattern":"hit", "severity":"advice"}))],
        false,
    );
    let report = lint(
        vec![d],
        input("hit"),
        &Limits {
            text_bytes: 2,
            ..Limits::default()
        },
    );
    assert!(report.passes());
    assert_eq!(report.findings[0].rule, "lint-incomplete");
    assert_eq!(report.skipped.len(), 1);
}

#[test]
fn syntax_and_text_limits_keep_both_incomplete_findings() {
    let report = lint(
        vec![doc(
            vec![
                rule(json!({"id":"syntax-sample", "query":"(identifier) @finding"})),
                rule(json!({"id":"text-sample", "pattern":"hit", "severity":"advice"})),
            ],
            true,
        )],
        input("fn hit() {}"),
        &Limits {
            parse: Duration::ZERO,
            text_bytes: 0,
            ..Limits::default()
        },
    );
    assert_eq!(report.findings.len(), 2, "{:?}", report.findings);
    assert!(report.findings.iter().all(|f| f.rule == "lint-incomplete"));
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.severity == adlc_lint::Severity::Error)
    );
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.severity == adlc_lint::Severity::Advice)
    );
    assert!(!report.passes());
}
