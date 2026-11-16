use adlc_lint::{Doc, Grammar, Input, Limits, Linter, Severity};
use std::collections::BTreeSet;

fn document() -> Doc {
    let root = env!("CARGO_MANIFEST_DIR");
    Doc {
        source: "packs/rust/lint.json".into(),
        text: std::fs::read_to_string(format!("{root}/../../packs/rust/lint.json"))
            .expect("pack Rust rules"),
        files: vec!["**/*.rs".into()],
        grammars: vec![Grammar {
            name: "rust.wasm".into(),
            files: vec!["**/*.rs".into()],
            bytes: std::fs::read(format!("{root}/../../packs/rust/rust.wasm")).unwrap(),
        }],
    }
}

#[test]
fn rust_rules_compile_match_exactly_and_cover_the_table() {
    super::rule_cases::check(
        document(),
        include_str!("../../../../conformance/vectors/lint/rust.jsonl"),
        &[
            "shell-command-from-values",
            "sql-built-from-values",
            "sql-all-columns",
            "secret-equality-compare",
            "jwt-read-unverified",
            "tls-checks-off",
            "self-call-no-depth",
            "nesting-limit",
            "dropped-error",
            "unsafe-without-safety-note",
        ],
        &[
            "sql-all-columns",
            "self-call-no-depth",
            "nesting-limit",
            "dropped-error",
            "unsafe-without-safety-note",
        ],
    );
}

#[test]
fn repository_support_fixtures_have_no_rust_rule_errors() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut inputs = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        let support = entry.unwrap().path().join("tests/support");
        if !support.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(support).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                inputs.push(Input {
                    unchanged_rename: false,
                    renamed_from: None,
                    path: path.strip_prefix(&root).unwrap().to_str().unwrap().into(),
                    bytes: std::fs::read(path).unwrap(),
                    changed: None,
                    test: true,
                });
            }
        }
    }
    assert!(!inputs.is_empty(), "support fixtures must be checked");
    let mut linter = Linter::load(vec![document()]).unwrap();
    let report = linter.lint(&inputs, &BTreeSet::new(), &Limits::default());
    let errors: Vec<_> = report
        .findings
        .iter()
        .filter(|finding| finding.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    println!(
        "Checked {} repository support files without errors",
        inputs.len()
    );
}
