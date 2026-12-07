use super::support::*;
use adlc_lint::{COMMON_RULES, Doc, Input, Limits, Linter, Report, Severity};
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

/// The severities of the `lint-incomplete` findings in `report`.
fn incomplete(report: &Report) -> Vec<Severity> {
    report
        .findings
        .iter()
        .filter(|f| f.rule == "lint-incomplete")
        .map(|f| f.severity)
        .collect()
}

/// One load of the common rules checks every input that needs only them.
#[test]
fn oversized_inputs_under_the_common_rules() {
    let mut linter = Linter::load(vec![common_doc()]).unwrap();
    let known = known(&linter);
    let mut check = |i: Input, limits: &Limits| linter.lint(&[i], &known, limits);
    // Text over the small limit takes the same oversize path as 5 MB of text, without its time.
    let big = "xxxx";
    let with = |path: &str, text: &str| {
        let mut i = input(text);
        i.path = path.into();
        i
    };
    // Lock files, images, maps and minified files pass without a scan.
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
        let mut i = with(path, big);
        i.changed = Some([1].into());
        let report = check(i, &limits());
        assert!(
            report.passes() && report.skipped.is_empty(),
            "{path}: {report:?}"
        );
    }
    // Other text fails once, and a file ignore cannot hide it.
    let ignored = format!(
        "// adlc-lint-ignore-file lint-incomplete -- This fixture exercises trusted generated expressions\n{big}"
    );
    for path in ["src/big.rs", "config/data.json"] {
        let report = check(with(path, &ignored), &limits());
        assert!(!report.passes(), "{path}: {report:?}");
        assert_eq!(incomplete(&report), [Severity::Error], "{path}: {report:?}");
        assert_eq!(report.skipped.len(), 1, "{path}");
    }
    // A rename passes only when the old path was outside every scan, so its text was checked before.
    for (from, test, passes) in [
        (None, false, false),
        (Some("src/previous.rs"), false, true),
        (Some("vendor/input.lock"), false, false),
        (Some("src/previous.rs"), true, false),
    ] {
        let mut i = input(big);
        i.renamed_from = from.map(|from| (from.into(), test));
        let report = check(i, &limits());
        assert_eq!(report.passes(), passes, "{from:?}, test={test}: {report:?}");
        assert_eq!(report.findings.is_empty(), passes, "{from:?}: {report:?}");
        assert_eq!(report.skipped.len(), 1, "{from:?}");
    }
    // Run references and runtime-built secrets fail when scanned and when too long to scan.
    for text in [
        "include_str!(\"../.adlc/changes/T-1/spec.md\");".to_string(),
        ["ghp_", &"a".repeat(36)].concat(),
    ] {
        assert!(!check(input(&text), &Limits::default()).passes(), "{text}");
        let report = check(input(&text), &limits());
        assert!(!report.passes(), "{report:?}");
        assert_eq!(report.findings.len(), 1, "{report:?}");
        assert_eq!(incomplete(&report), [Severity::Error], "{report:?}");
        assert_eq!(report.skipped.len(), 1);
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
    let text = "xxxx";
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
        let mut i = input(text);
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
        let report = lint(vec![common_doc(), scoped], i, &limits());
        assert_eq!(
            incomplete(&report),
            expected.into_iter().collect::<Vec<_>>(),
            "{files}, {rule_files}, {exclude}, {tests}: {report:?}"
        );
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
