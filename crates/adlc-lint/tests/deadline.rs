use adlc_lint::{Doc, Input, Limits, Linter};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

fn check(deadline: Option<Instant>) -> adlc_lint::Report {
    let doc = Doc {
        source: "synthetic".into(),
        text: r#"{"schema":"adlc.lint/1","rules":[{"id":"sample","severity":"error","message":"Found sample.","fix":"Remove sample.","pattern":"hit"}]}"#.into(),
        files: vec!["**".into()],
        grammars: vec![],
    };
    let input = Input {
        path: "tests/sample.rs".into(),
        bytes: b"hit".to_vec(),
        changed: None,
        test: true,
        renamed_from: None,
    };
    Linter::load(vec![doc]).unwrap().lint(
        &[input],
        &BTreeSet::new(),
        &Limits {
            deadline,
            ..Limits::default()
        },
    )
}

#[test]
fn passed_deadline_cuts_before_error_finding_and_is_not_a_pass() {
    let report = check(Some(Instant::now()));
    assert_eq!(report.cut.as_deref(), Some("tests/sample.rs"));
    assert!(report.findings.is_empty());
    assert!(!report.passes());
}

#[test]
fn input_parse_limit_remains_an_error_when_deadline_is_not_the_limit() {
    let doc = Doc {
        source: "synthetic".into(),
        text: r#"{"schema":"adlc.lint/1","rules":[{"id":"sample","severity":"error","message":"Found sample.","fix":"Remove sample.","query":"(identifier) @finding"}]}"#.into(),
        files: vec!["**".into()],
        grammars: vec![adlc_lint::Grammar {
            name: "rust.wasm".into(),
            files: vec!["**".into()],
            bytes: std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packs/rust/rust.wasm")).unwrap(),
        }],
    };
    let input = Input {
        path: "tests/sample.rs".into(),
        bytes: b"fn sample() {}".to_vec(),
        changed: None,
        test: true,
        renamed_from: None,
    };
    let report = Linter::load(vec![doc]).unwrap().lint(
        &[input],
        &BTreeSet::new(),
        &Limits {
            parse: Duration::ZERO,
            deadline: Some(Instant::now() + Duration::from_secs(30)),
            ..Limits::default()
        },
    );
    assert_eq!(report.cut, None);
    assert_eq!(report.findings[0].rule, "lint-incomplete");
    assert!(!report.passes());
}

#[test]
fn no_deadline_preserves_findings() {
    let report = check(None);
    assert_eq!(report.cut, None);
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].rule, "sample");
    assert!(!report.passes());
}
