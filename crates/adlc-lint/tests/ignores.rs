mod support;
use adlc_lint::{Limits, Linter, listing};
use serde_json::json;
use support::*;

const REASON: &str = "This sample exercises the documented fallback behavior";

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
        "sample -- three lengthy words",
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
fn unused_advice_can_be_ignored_but_reason_errors_cannot() {
    let report = check(&format!(
        "// adlc-lint-ignore-file ignore-unused -- {REASON}\n// adlc-lint-ignore sample -- {REASON}\nmiss"
    ));
    assert!(report.findings.is_empty());
    assert!(report.ignores[0].used);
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
