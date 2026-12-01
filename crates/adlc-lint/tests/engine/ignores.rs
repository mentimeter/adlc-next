use super::support::*;
use adlc_lint::{Limits, Linter, listing};
use serde_json::json;
use std::time::Duration;

const REASON: &str = "This sample exercises the documented fallback behavior";

#[test]
fn invalid_unchanged_ignore_is_listed_when_only_its_target_changes() {
    let mut i = input("// adlc-lint-ignore sample\nmiss");
    i.changed = Some([2].into());
    let report = lint(
        vec![doc(vec![rule(json!({"pattern":"hit"}))], false)],
        i,
        &Limits::default(),
    );
    assert!(report.findings.is_empty());
    assert!(report.passes());
    assert_eq!(report.ignores.len(), 1);
    assert_eq!(report.ignores[0].line, 1);
    assert_eq!(report.ignores[0].target, 2);
    assert!(report.ignores[0].reason.is_empty());
    assert!(!report.ignores[0].used);
}

fn check(text: &str) -> adlc_lint::Report {
    run(vec![rule(json!({"pattern":"hit"}))], text, false)
}

#[test]
fn trailing_standalone_stacked_and_file_ignores() {
    for text in [
        format!("hit // adlc-lint-ignore sample -- {REASON}"),
        format!("// adlc-lint-ignore sample -- {REASON}\n\nhit"),
        format!(
            "// adlc-lint-ignore sample -- {REASON}\n# adlc-lint-ignore sample -- {REASON}\nhit"
        ),
        format!("// adlc-lint-ignore-file sample -- {REASON}\nhit\nhit"),
    ] {
        let report = check(&text);
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert!(report.ignores.iter().all(|i| i.used));
    }
}

#[test]
fn standalone_ignore_targets_code_with_a_trailing_ignore() {
    let report = run(
        vec![
            rule(json!({"pattern":"hit"})),
            rule(json!({"id":"other", "pattern":"other"})),
        ],
        &format!(
            "// adlc-lint-ignore sample -- {REASON}\nhit(); // adlc-lint-ignore other -- {REASON}\nhit();"
        ),
        false,
    );
    assert_eq!(report.ignores[0].target, 2);
    assert!(report.ignores[0].used);
    let samples: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule == "sample")
        .map(|f| f.line)
        .collect();
    assert_eq!(samples, vec![3]);
}

#[test]
fn incomplete_checks_cannot_be_ignored() {
    let report = lint(
        vec![doc(
            vec![rule(json!({"query":"(identifier) @finding"}))],
            true,
        )],
        input(&format!(
            "// adlc-lint-ignore-file lint-incomplete -- {REASON}\nfn sample() {{}}"
        )),
        &Limits {
            parse: Duration::ZERO,
            ..Limits::default()
        },
    );
    let errors: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.severity == adlc_lint::Severity::Error)
        .map(|f| f.rule.as_str())
        .collect();
    assert_eq!(errors, vec!["ignore-needs-reason", "lint-incomplete"]);
    assert!(!report.passes());
}

#[test]
fn all_comment_marks_and_closing_marks() {
    for (start, end) in [
        ("//", ""),
        ("#", ""),
        ("/*", " */"),
        ("<!--", " -->"),
        ("--", ""),
        (";", ""),
    ] {
        let report = check(&format!(
            "{start} adlc-lint-ignore sample -- {REASON}{end}\nhit"
        ));
        assert!(report.findings.is_empty(), "{start}");
        assert_eq!(report.ignores[0].reason, REASON);
    }
}

#[test]
fn invalid_reasons_and_ids_cannot_suppress() {
    for suffix in [
        "sample",
        "sample -- false positive",
        "sample -- unquestionably harmless placeholder",
        "sample -- this is a false positive",
        "sample -- it is really just intended here",
        "sample -- fine fine fine fine fine",
        "sample -- This is safe, it is safe here",
        "sample -- Ignored. This is really just ignored.",
        "absent -- This sample exercises the documented fallback behavior",
        "ignore-needs-reason -- This sample exercises the documented fallback behavior",
    ] {
        let report = check(&format!("// adlc-lint-ignore {suffix}\nhit"));
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.rule == "ignore-needs-reason"),
            "{suffix}"
        );
        assert!(report.findings.iter().any(|f| f.rule == "sample"));
    }
}

#[test]
fn reason_needs_twenty_characters_even_with_enough_meaningful_words() {
    let reason = "a b c d e f";
    assert!(reason.split_whitespace().count() >= 4);
    assert!(reason.chars().count() < 20);
    let report = check(&format!("// adlc-lint-ignore sample -- {reason}\nhit"));
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.rule == "ignore-needs-reason")
    );
    assert!(report.findings.iter().any(|f| f.rule == "sample"));
}

#[test]
fn unused_advice_can_be_ignored_but_reason_errors_cannot() {
    let report = check(&format!(
        "// adlc-lint-ignore-file ignore-unused,sample -- {REASON}\n// adlc-lint-ignore sample -- {REASON}\nmiss\nhit"
    ));
    assert!(report.findings.is_empty());
    assert!(report.ignores[0].used);
    assert!(!report.ignores[1].used);
    let report = check(&format!(
        "// adlc-lint-ignore-file ignore-needs-reason -- {REASON}\n// adlc-lint-ignore sample\nhit"
    ));
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.rule == "ignore-needs-reason")
    );
    assert!(report.findings.iter().any(|f| f.rule == "sample"));
}

#[test]
fn file_ignore_cannot_suppress_its_own_unused_advice() {
    let report = check(&format!(
        "// adlc-lint-ignore-file ignore-unused -- {REASON}\nmiss"
    ));
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].rule, "ignore-unused");
    assert_eq!(report.findings[0].line, 1);
    assert!(!report.ignores[0].used);
}

#[test]
fn unused_file_ignores_cannot_hide_each_others_advice() {
    let report = check(&format!(
        "// adlc-lint-ignore-file ignore-unused -- {REASON}\n// adlc-lint-ignore-file ignore-unused -- {REASON}\nmiss"
    ));
    let findings: Vec<_> = report
        .findings
        .iter()
        .map(|f| (f.rule.as_str(), f.line))
        .collect();
    assert_eq!(findings, vec![("ignore-unused", 1), ("ignore-unused", 2)]);
    assert!(report.ignores.iter().all(|ignore| !ignore.used));
}

#[test]
fn unused_and_changed_ignore_problems() {
    assert_eq!(
        check(&format!("// adlc-lint-ignore sample -- {REASON}\nmiss")).findings[0].rule,
        "ignore-unused"
    );
    let mut i = input("// adlc-lint-ignore sample\nhit\nmiss");
    i.changed = Some([3].into());
    assert!(
        lint(
            vec![doc(vec![rule(json!({"pattern":"hit"}))], false)],
            i,
            &Limits::default()
        )
        .findings
        .is_empty()
    );
}

#[test]
fn uses_all_findings_before_changed_line_filter_and_lists_changed_targets() {
    let mut i = input(&format!(
        "// adlc-lint-ignore sample -- {REASON}\nhit\nmiss"
    ));
    let d = doc(vec![rule(json!({"pattern":"hit"}))], false);
    i.changed = Some([1].into());
    let report = lint(vec![d.clone()], i.clone(), &Limits::default());
    assert!(report.findings.is_empty());
    assert!(report.ignores[0].used);
    i.changed = Some([2].into());
    let report = lint(vec![d], i, &Limits::default());
    assert!(report.findings.is_empty());
    assert_eq!(report.ignores.len(), 1);
    assert!(report.ignores[0].used);
}

#[test]
fn inline_markdown_and_other_tools_do_not_suppress() {
    for text in [
        "`// adlc-lint-ignore sample`\nhit",
        "// eslint-disable-next-line x\nhit",
    ] {
        let report = check(text);
        assert_eq!(lines(&report), vec![2]);
        assert!(report.ignores.is_empty());
    }
}

#[test]
fn cross_doc_known_ids_and_report_fields() {
    let first = doc(vec![rule(json!({"pattern":"hit"}))], false);
    let second = doc(vec![rule(json!({"id":"second", "pattern":"hit"}))], false);
    let mut linter = Linter::load(vec![first, second]).unwrap();
    let known = ["sample".into(), "second".into(), "not-loaded".into()].into();
    let report = linter.lint(&[input(&format!("// adlc-lint-ignore sample,second -- {REASON}\nhit\n// adlc-lint-ignore not-loaded -- {REASON}\nmiss"))], &known, &Limits::default());
    assert!(report.findings.iter().all(|f| f.rule == "ignore-unused"));
    let ignore = &report.ignores[0];
    assert_eq!(ignore.rules, vec!["sample", "second"]);
    assert_eq!(ignore.reason, REASON);
    assert_eq!(ignore.target, 2);
    assert_eq!(ignore.scope, "line");
    assert!(ignore.used);
}

#[test]
fn listing_needs_no_grammar() {
    let text = format!("// adlc-lint-ignore sample -- {REASON}\nhit");
    let entries = listing("sample", &text, &[2].into());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].kind, "adlc-lint");
    assert_eq!(entries[0].target, Some(2));
}

#[test]
fn config_ignores_are_listed_for_covered_changed_files() {
    let mut linter = Linter::load(vec![doc(vec![rule(json!({"pattern":"hit"}))], false)]).unwrap();
    let known = linter.ids();
    let config = json!({"lint":{"ignore":[
        {"rules":["sample"],"paths":["src/*.rs"],"reason":REASON},
        {"rules":["sample"],"paths":["docs/**"],"reason":REASON}
    ]}})
    .to_string();
    let entries = adlc_lint::path_ignores(Some(&config), &known).unwrap();
    assert_eq!(entries.len(), 2);
    let report = linter.lint_with(&[input("hit")], &known, &Limits::default(), &entries);
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert_eq!(report.ignores.len(), 1, "{:?}", report.ignores);
    let listed = &report.ignores[0];
    assert_eq!(
        (
            listed.path.as_str(),
            listed.scope.as_str(),
            listed.line,
            listed.used
        ),
        ("src/sample.rs", "config", 0, true)
    );
    assert_eq!(listed.paths, ["src/*.rs"]);
    assert_eq!(listed.reason, REASON);
    let schema = adlc_ticket::schema::Schema::parse(include_str!(
        "../../schema/adlc.lint-report-1.schema.json"
    ))
    .unwrap();
    assert!(schema.validate(&report.to_json()).is_empty());

    let mut clean = input("miss");
    let report = linter.lint_with(
        std::slice::from_ref(&clean),
        &known,
        &Limits::default(),
        &entries,
    );
    assert!(!report.ignores[0].used);
    clean.changed = Some(Default::default());
    let report = linter.lint_with(&[clean], &known, &Limits::default(), &entries);
    assert!(report.ignores.is_empty(), "{:?}", report.ignores);
}

#[test]
fn config_ignores_without_config_or_setting_are_empty() {
    let known = std::collections::BTreeSet::from(["sample".to_string()]);
    assert!(adlc_lint::path_ignores(None, &known).unwrap().is_empty());
    assert!(
        adlc_lint::path_ignores(Some("{}"), &known)
            .unwrap()
            .is_empty()
    );
    assert!(
        adlc_lint::path_ignores(Some(r#"{"lint":{}}"#), &known)
            .unwrap()
            .is_empty()
    );
    for bad in [
        "{",
        r#"{"lint":[]}"#,
        r#"{"lint":{"ignore":{}}}"#,
        r#"{"lint":{"other":[]}}"#,
    ] {
        let error = adlc_lint::path_ignores(Some(bad), &known).unwrap_err();
        assert!(error.next.contains("lint.ignore"), "{bad}: {error}");
    }
}

#[test]
fn too_broad_globs_have_no_literal_path_part() {
    for glob in ["**", "*", "**/*", "*.json", "**/*.json", "*/**"] {
        assert!(adlc_lint::too_broad(glob), "{glob}");
    }
    for glob in [
        "fixtures/**",
        "package.json",
        "**/package-lock.json",
        "a/*.json",
    ] {
        assert!(!adlc_lint::too_broad(glob), "{glob}");
    }
}
