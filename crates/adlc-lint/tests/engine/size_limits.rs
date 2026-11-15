use super::support::*;
use adlc_lint::{COMMON_RULES, Doc, Limits, Severity};
use serde_json::json;

fn limits() -> Limits {
    Limits {
        text_bytes: 3,
        ..Limits::default()
    }
}

#[test]
fn oversized_error_text_rules_fail_once_and_cannot_be_ignored() {
    let rules = vec![
        rule(json!({"pattern":"hit"})),
        rule(json!({"id":"other-error", "pattern":"miss"})),
        rule(json!({"id":"advice", "severity":"advice", "pattern":"hit"})),
    ];
    for text in [
        "hit!",
        "// adlc-lint-ignore-file lint-incomplete -- This fixture exercises trusted generated expressions\nhit!",
    ] {
        let mut i = input(text);
        i.changed = Some([2].into());
        let report = lint(vec![doc(rules.clone(), false)], i, &limits());
        assert!(!report.passes(), "{report:?}");
        let findings: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.rule == "lint-incomplete")
            .collect();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Error);
        assert!(findings[0].message.contains("split"));
        assert!(findings[0].fix.contains("Split"));
        assert_eq!(report.skipped.len(), 1);
    }
}

#[test]
fn oversized_advice_only_still_passes() {
    let report = lint(
        vec![doc(
            vec![rule(json!({"pattern":"hit", "severity":"advice"}))],
            false,
        )],
        input("hit!"),
        &limits(),
    );
    assert!(report.passes());
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].rule, "lint-incomplete");
    assert_eq!(report.findings[0].severity, Severity::Advice);
    assert_eq!(report.skipped.len(), 1);
}

#[test]
fn oversized_unselected_rules_and_unchanged_files_produce_nothing() {
    for (selection, test) in [
        (json!({"files":["**/*.ts"]}), false),
        (json!({"exclude":["src/**"]}), false),
        (json!({"tests":"skip"}), true),
        (json!({"tests":"only"}), false),
    ] {
        let mut r = rule(json!({"pattern":"hit"}));
        r.as_object_mut()
            .unwrap()
            .extend(selection.as_object().unwrap().clone());
        let mut i = input("hit!");
        i.test = test;
        let report = lint(vec![doc(vec![r], false)], i, &limits());
        assert!(report.findings.is_empty(), "{report:?}");
        assert!(report.skipped.is_empty());
    }
    for severity in ["error", "advice"] {
        let mut i = input("hit!");
        i.changed = Some(Default::default());
        let report = lint(
            vec![doc(
                vec![rule(json!({"pattern":"hit", "severity":severity}))],
                false,
            )],
            i,
            &limits(),
        );
        assert!(report.findings.is_empty());
        assert!(report.skipped.is_empty());
    }
}

#[test]
fn text_at_the_exact_limit_is_scanned() {
    let report = lint(
        vec![doc(vec![rule(json!({"pattern":"hit"}))], false)],
        input("hit"),
        &limits(),
    );
    assert!(!report.passes());
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].rule, "sample");
    assert!(report.skipped.is_empty());
}

#[test]
fn oversized_common_rules_fail_for_run_references_and_runtime_built_secrets() {
    for text in [
        "include_str!(\"../.adlc/changes/T-1/spec.md\");".to_string(),
        ["ghp_", &"a".repeat(36)].concat(),
    ] {
        let d = Doc {
            source: "common".into(),
            text: COMMON_RULES.into(),
            files: vec!["**".into()],
            grammars: vec![],
        };
        let scanned = lint(vec![d.clone()], input(&text), &Limits::default());
        assert!(!scanned.passes());
        let report = lint(vec![d], input(&text), &limits());
        assert!(!report.passes(), "{report:?}");
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].rule, "lint-incomplete");
        assert_eq!(report.findings[0].severity, Severity::Error);
        assert_eq!(report.skipped.len(), 1);
    }
}
