use super::support::*;
use adlc_lint::{COMMON_RULES, Doc, Limits, Severity};
use serde_json::json;

fn limits() -> Limits {
    Limits {
        text_bytes: 3,
        ..Limits::default()
    }
}

fn common_doc() -> Doc {
    Doc {
        source: "common".into(),
        text: COMMON_RULES.into(),
        files: vec!["**".into()],
        grammars: vec![],
    }
}

#[test]
fn oversized_common_excluded_types_pass() {
    let text = "x".repeat(5 * 1024 * 1024);
    for path in [
        "package-lock.json",
        "nested/package-lock.json",
        ".adlc/package-lock.json",
        "pnpm-lock.yaml",
        "Cargo.lock",
        "yarn.lock",
        "nested/Cargo.lock",
        "logo.png",
        "module.wasm",
        "bundle.js.map",
        "bundle.min.js",
    ] {
        let mut i = input(&text);
        i.path = path.into();
        i.changed = Some([1].into());
        let report = lint(vec![common_doc()], i, &Limits::default());
        assert!(report.passes(), "{path}: {report:?}");
        assert!(report.skipped.is_empty(), "{path}: {report:?}");
    }
}

#[test]
fn oversized_common_text_types_fail_and_cannot_be_ignored() {
    let text = format!(
        "// adlc-lint-ignore-file lint-incomplete -- This fixture exercises trusted generated expressions\n{}",
        "x".repeat(5 * 1024 * 1024)
    );
    for path in ["src/big.rs", "config/data.json"] {
        let mut i = input(&text);
        i.path = path.into();
        let report = lint(vec![common_doc()], i, &Limits::default());
        assert!(!report.passes(), "{path}: {report:?}");
        let findings: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.rule == "lint-incomplete")
            .collect();
        assert_eq!(findings.len(), 1, "{report:?}");
        assert_eq!(findings[0].severity, Severity::Error);
        assert_eq!(report.skipped.len(), 1);
    }
}

#[test]
fn oversized_unchanged_rename_skips_text_without_a_finding() {
    let text = "x".repeat(5 * 1024 * 1024);
    for unchanged_rename in [true, false] {
        let mut i = input(&text);
        i.unchanged_rename = unchanged_rename;
        let report = lint(vec![common_doc()], i, &Limits::default());
        assert_eq!(report.passes(), unchanged_rename, "{report:?}");
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.findings.is_empty(), unchanged_rename, "{report:?}");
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
fn oversized_rename_requires_old_path_coverage_in_every_document() {
    let text = "x".repeat(5 * 1024 * 1024);
    for (from, test, passes) in [
        ("vendor/input.lock", false, false),
        ("src/previous.rs", false, true),
        ("src/previous.rs", true, false),
    ] {
        let mut i = input(&text);
        i.unchanged_rename = true;
        i.renamed_from = Some((from.into(), test));
        let report = lint(vec![common_doc()], i, &Limits::default());
        assert_eq!(report.passes(), passes, "{from}, test={test}: {report:?}");
        assert_eq!(report.skipped.len(), 1);
    }
    for (files, rule_files, exclude, tests, old_test, severity, expected) in [
        (
            "src/**",
            "**",
            "never/**",
            "include",
            false,
            "error",
            Some(Severity::Error),
        ),
        (
            "**",
            "src/**",
            "never/**",
            "include",
            false,
            "error",
            Some(Severity::Error),
        ),
        (
            "**",
            "**",
            "old/**",
            "include",
            false,
            "error",
            Some(Severity::Error),
        ),
        (
            "**",
            "**",
            "never/**",
            "skip",
            true,
            "error",
            Some(Severity::Error),
        ),
        ("**", "**", "never/**", "include", false, "error", None),
        (
            "src/**",
            "**",
            "never/**",
            "include",
            false,
            "advice",
            Some(Severity::Advice),
        ),
    ] {
        let mut i = input(&text);
        i.unchanged_rename = true;
        i.renamed_from = Some(("old/source.rs".into(), old_test));
        let mut scoped = doc(
            vec![rule(json!({
                "pattern":"hit", "files":[rule_files], "exclude":[exclude],
                "tests":tests, "severity":severity
            }))],
            false,
        );
        scoped.files = vec![files.into()];
        // A covered common error rule must not hide an uncovered rule in another document.
        let report = lint(vec![common_doc(), scoped], i, &Limits::default());
        let findings: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.rule == "lint-incomplete")
            .collect();
        assert_eq!(
            findings.first().map(|f| f.severity),
            expected,
            "{files}, {rule_files}, {exclude}, {tests}: {report:?}"
        );
        assert_eq!(findings.len(), usize::from(expected.is_some()));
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
