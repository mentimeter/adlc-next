use adlc_lint::{COMMON_RULES, Doc, Input, Limits, Linter, Severity, listing};
use std::collections::BTreeSet;

fn document() -> Doc {
    Doc {
        source: "common".into(),
        text: COMMON_RULES.into(),
        files: vec!["**".into()],
        grammars: vec![],
    }
}

#[test]
fn common_rules_compile_match_exactly_and_cover_the_table() {
    super::rule_cases::check(
        document(),
        include_str!("../../../../conformance/vectors/lint/common.jsonl"),
        &[
            "run-data-reference",
            "secret-token-format",
            "secret-assigned-value",
            "url-with-password",
            "secret-named-file",
            "secret-named-file-maybe",
            "action-not-pinned",
            "workflow-write-all",
            "workflow-top-write-scope",
            "workflow-no-permissions",
            "workflow-expr-in-script",
            "workflow-input-in-script",
            "checkout-keeps-token",
            "download-piped-to-shell",
            "download-unverified",
            "docker-add-url-unchecked",
            "runner-package-unpinned",
            "lint-off-blanket",
            "lint-off-comment",
            "test-reads-source-file",
            "test-names-mutation-switch",
        ],
        &[
            "secret-named-file-maybe",
            "workflow-top-write-scope",
            "workflow-no-permissions",
            "workflow-input-in-script",
            "checkout-keeps-token",
            "runner-package-unpinned",
            "lint-off-comment",
        ],
    );
}

#[test]
fn disable_forms_have_the_required_severity_and_listing() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    for (text, expected) in [
        (
            "/* eslint-disable */",
            Some(("lint-off-blanket", Severity::Error)),
        ),
        (
            "// oxlint-disable-next-line",
            Some(("lint-off-blanket", Severity::Error)),
        ),
        (
            "// eslint-disable-next-line no-eval",
            Some(("lint-off-comment", Severity::Advice)),
        ),
        (
            "#![allow(warnings)]",
            Some(("lint-off-blanket", Severity::Error)),
        ),
        (
            "#![allow(warnings, reason = \"Generated interface requires these unused entries\")]",
            Some(("lint-off-blanket", Severity::Error)),
        ),
        (
            "#[allow(dead_code)]",
            Some(("lint-off-comment", Severity::Advice)),
        ),
        (
            "#[allow(dead_code, reason = \"Generated interface requires this unused entry\")]",
            None,
        ),
    ] {
        let report = linter.lint(
            &[Input {
                renamed_from: None,
                path: "src/sample.rs".into(),
                bytes: text.as_bytes().to_vec(),
                changed: None,
                test: false,
            }],
            &BTreeSet::new(),
            &Limits::default(),
        );
        if let Some((rule, severity)) = expected {
            assert_eq!(report.findings.len(), 1, "{text}: {:?}", report.findings);
            assert_eq!(report.findings[0].rule, rule);
            assert_eq!(report.findings[0].severity, severity);
            assert_eq!(report.listed.len(), 1, "disable comments must reach review");
        } else {
            assert!(report.findings.is_empty());
            assert!(report.listed.is_empty());
        }
    }
}

#[test]
fn listing_needs_no_grammars_and_keeps_own_ignores_and_other_disables() {
    let text = "// adlc-lint-ignore lint-off-comment -- This fixture checks a deliberate compatibility escape\n// eslint-disable-next-line no-eval\nrun();\n#[allow(dead_code, reason = \"Generated interface requires this unused entry\")]";
    let entries = listing("src/sample.rs", text, &BTreeSet::from([1, 2, 3, 4]));
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].kind, "adlc-lint");
    assert_eq!(entries[0].target, Some(2));
    assert_eq!(entries[1].kind, "other-tool");
    assert_eq!(entries[1].rule.as_deref(), Some("lint-off-comment"));
    assert!(listing("src/sample.rs", text, &BTreeSet::from([3])).is_empty());
}

#[test]
fn committed_cases_and_rules_do_not_hold_credential_shapes() {
    // Keep this independent from the rule document: a weakened rule must not weaken this guard.
    let detector = regex::Regex::new(concat!(
        r"(?:AKIA|ASIA)[A-Z0-9]{16}|gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{60}|",
        r"xox[abprs]-[A-Za-z0-9-]{10,}|https://hooks[.]slack[.]com/services/[A-Za-z0-9/]{20,}|",
        r"[rs]k_live_[A-Za-z0-9]{20,}|AIza[A-Za-z0-9_-]{35}|npm_[A-Za-z0-9]{36}|",
        r"sntry[su]_[A-Za-z0-9_-]{30,}|sk-(?:ant-api\d+-|proj-)?[A-Za-z0-9_-]{20,}|",
        r"(?:vcp_|vercel_)[A-Za-z0-9_-]{20,}|-----BEGIN ",
        r"(?:(?:[A-Z0-9]+ )?PRIVATE KEY|PGP PRIVATE KEY BLOCK)-----"
    ))
    .unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut paths = vec![
        root.join("rules"),
        root.join("tests"),
        root.join("README.md"),
        root.join("../../conformance/vectors/lint"),
        root.join("../../packs/typescript/lint.json"),
        root.join("../../packs/rust/lint.json"),
    ];
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            paths.extend(
                std::fs::read_dir(&path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
        } else {
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                !detector.is_match(&text),
                "split credential shapes and generate random-looking values at run time in {}",
                path.display()
            );
        }
    }
    let synthetic = ["ghp_", &"a".repeat(36)].concat();
    assert!(detector.is_match(&synthetic));
}
