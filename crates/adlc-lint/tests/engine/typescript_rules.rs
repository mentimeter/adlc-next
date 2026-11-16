use super::rule_cases::Text;
use adlc_lint::{Doc, Grammar, Input, Limits, Linter};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const IDS: &[&str] = &[
    "fs-path-from-request",
    "fetch-host-from-request",
    "redirect-to-request-url",
    "navigate-to-unchecked-url",
    "sql-built-from-values",
    "sql-all-columns",
    "shell-command-from-values",
    "proto-key-write",
    "secret-equality-compare",
    "jwt-read-unverified",
    "file-wide-server-actions",
    "raw-html-prop",
    "regex-from-input",
    "self-call-no-depth",
    "dropped-error",
    "nesting-limit",
    "test-finds-by-structure",
    "code-from-string",
    "tls-checks-off",
    "weak-random-secret",
    "forwarded-host-origin",
];

#[derive(Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Expected {
    rule: String,
    line: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    section: String,
    issue: u64,
    #[serde(rename = "for")]
    rule: String,
    file: String,
    text: Text,
    changed: Option<BTreeSet<usize>>,
    expect: BTreeSet<Expected>,
}

fn cases() -> Vec<Case> {
    include_str!("../../../../conformance/vectors/lint/typescript.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("valid synthetic case"))
        .collect()
}

fn document() -> Doc {
    let root = env!("CARGO_MANIFEST_DIR");
    Doc {
        source: "packs/typescript/lint.json".into(),
        text: std::fs::read_to_string(format!("{root}/../../packs/typescript/lint.json"))
            .expect("pack rule document"),
        files: vec!["**/*.ts".into(), "**/*.tsx".into()],
        grammars: [("tsx", "**/*.tsx"), ("typescript", "**/*.ts")]
            .into_iter()
            .map(|(name, glob)| Grammar {
                name: format!("{name}.wasm"),
                files: vec![glob.into()],
                bytes: std::fs::read(format!("{root}/../../packs/typescript/{name}.wasm")).unwrap(),
            })
            .collect(),
    }
}

#[test]
fn typescript_cases_match_exactly_on_both_grammars() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    let mut failures = Vec::new();
    for case in cases() {
        assert_eq!(case.section, "11.3");
        assert_eq!(case.issue, 182);
        // Ordinary source cases exercise both parsers; JSX cases require their own parser.
        let paths = if case.file.ends_with(".tsx") {
            vec![case.file.clone()]
        } else {
            vec![case.file.clone(), format!("{}x", case.file)]
        };
        for path in paths {
            let report = linter.lint(
                &[Input {
                    unchanged_rename: false,
                    renamed_from: None,
                    test: path.contains(".test.")
                        || path.contains(".spec.")
                        || path.contains("/__tests__/"),
                    path: path.clone(),
                    bytes: case.text.joined(&case.id).into_bytes(),
                    changed: case.changed.clone(),
                }],
                &BTreeSet::new(),
                &Limits::default(),
            );
            let actual: BTreeSet<_> = report
                .findings
                .iter()
                .map(|finding| Expected {
                    rule: finding.rule.clone(),
                    line: finding.line,
                })
                .collect();
            if actual != case.expect {
                failures.push(format!(
                    "{} ({path}): expected {:?}, got {actual:?}",
                    case.id, case.expect
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn typescript_rule_ids_severities_grammar_selection_and_coverage() {
    let doc = document();
    let data: Value = serde_json::from_str(&doc.text).unwrap();
    let schema =
        adlc_ticket::schema::Schema::parse(include_str!("../../schema/adlc.lint-1.schema.json"))
            .unwrap();
    assert!(schema.validate(&data).is_empty());
    let linter = Linter::load(vec![doc]).expect("all queries compile on both selected grammars");
    let ids: BTreeSet<_> = IDS.iter().map(|id| id.to_string()).collect();
    assert_eq!(linter.ids(), ids);
    let advice = [
        "sql-all-columns",
        "file-wide-server-actions",
        "regex-from-input",
        "self-call-no-depth",
        "dropped-error",
        "nesting-limit",
        "test-finds-by-structure",
        "forwarded-host-origin",
    ];
    for rule in data["rules"].as_array().unwrap() {
        let id = rule["id"].as_str().unwrap();
        assert_eq!(
            rule["severity"],
            if advice.contains(&id) {
                "advice"
            } else {
                "error"
            }
        );
        if id == "raw-html-prop" {
            assert_eq!(rule["grammars"], serde_json::json!(["tsx.wasm"]));
        } else {
            assert!(
                rule.get("grammars").is_none(),
                "{id} must cover both grammars"
            );
        }
    }
    let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut case_ids = BTreeSet::new();
    for case in cases() {
        assert!(case_ids.insert(case.id.clone()), "duplicate {}", case.id);
        assert!(ids.contains(&case.rule), "unknown case rule {}", case.rule);
        let count = counts.entry(case.rule.clone()).or_default();
        if case.expect.iter().any(|e| e.rule == case.rule) {
            count.0 += 1;
        } else {
            count.1 += 1;
        }
    }
    for id in IDS {
        let count = counts.get(*id).expect("cases for every rule");
        assert!(count.0 >= 2 && count.1 >= 2, "{id}: {count:?}");
    }
}

#[test]
fn jsx_comment_ignores_target_the_next_element_and_strip_the_closer() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    for opener in ["{/*", "{ /*", "{  /*"] {
        let report = linter.lint(&[Input {
            unchanged_rename: false,
            renamed_from: None,
            path: "src/view.tsx".into(),
            bytes: format!("const view = <section>\n{opener} adlc-lint-ignore raw-html-prop -- This fixture checks trusted server markup */}}\n<div dangerouslySetInnerHTML={{{{__html: markup}}}} />\n</section>;").into_bytes(),
            changed: None, test: false,
        }], &BTreeSet::new(), &Limits::default());
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert_eq!(report.ignores.len(), 1);
        let ignore = &report.ignores[0];
        assert_eq!(ignore.target, 3);
        assert_eq!(ignore.reason, "This fixture checks trusted server markup");
        assert!(ignore.used);
    }
}

#[test]
fn braces_without_comment_marks_do_not_create_ignores() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    let report = linter.lint(&[Input {
        unchanged_rename: false,
        renamed_from: None,
        path: "src/sample.ts".into(),
        bytes: b"const note = '{ adlc-lint-ignore code-from-string -- This fixture checks trusted generated code }';\neval(source);".to_vec(),
        changed: None, test: false,
    }], &BTreeSet::new(), &Limits::default());
    assert!(report.ignores.is_empty());
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].rule, "code-from-string");
}

#[test]
fn backticks_before_braced_comments_do_not_create_ignores() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    for prefix in ["`", "// see `"] {
        let report = linter.lint(&[Input {
            unchanged_rename: false,
            renamed_from: None,
            path: "src/view.tsx".into(),
            bytes: format!("{prefix}{{/* adlc-lint-ignore raw-html-prop -- This fixture checks trusted server markup */}}`\nconst view = <div dangerouslySetInnerHTML={{{{__html: markup}}}} />;").into_bytes(),
            changed: None, test: false,
        }], &BTreeSet::new(), &Limits::default());
        assert!(report.ignores.is_empty(), "{:?}", report.ignores);
        assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
        assert_eq!(report.findings[0].rule, "raw-html-prop");
    }
}

#[test]
fn element_delimiters_before_braced_comments_still_allow_ignores() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    let report = linter.lint(&[Input {
        unchanged_rename: false,
        renamed_from: None,
        path: "src/view.tsx".into(),
        bytes: b"const view = <div>{/* adlc-lint-ignore raw-html-prop -- This fixture checks trusted server markup */}<span dangerouslySetInnerHTML={{__html: markup}} /></div>;".to_vec(),
        changed: None, test: false,
    }], &BTreeSet::new(), &Limits::default());
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert_eq!(report.ignores.len(), 1);
    assert_eq!(
        report.ignores[0].reason,
        "This fixture checks trusted server markup"
    );
    assert!(report.ignores[0].used);
}

#[test]
fn a_block_comment_between_attributes_targets_the_flagged_attribute_line() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    let report = linter.lint(&[Input {
        unchanged_rename: false,
        renamed_from: None,
        path: "src/view.tsx".into(),
        bytes: b"const view = <div\n/* adlc-lint-ignore raw-html-prop -- This fixture checks trusted server markup */\ndangerouslySetInnerHTML={{__html: markup}}\n/>;".to_vec(),
        changed: None, test: false,
    }], &BTreeSet::new(), &Limits::default());
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert_eq!(report.ignores.len(), 1);
    assert_eq!(report.ignores[0].target, 3);
    assert!(report.ignores[0].used);
}

#[test]
fn block_comment_reasons_stop_before_following_code() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    let report = linter.lint(&[Input {
        unchanged_rename: false,
        renamed_from: None,
        path: "src/run.ts".into(),
        bytes: b"const fixture = true; /* adlc-lint-ignore code-from-string -- This fixture exercises trusted generated code */ eval(source);".to_vec(),
        changed: None, test: false,
    }], &BTreeSet::new(), &Limits::default());
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert_eq!(report.ignores.len(), 1);
    assert_eq!(
        report.ignores[0].reason,
        "This fixture exercises trusted generated code"
    );
    assert!(report.ignores[0].used);
}

#[test]
fn inline_braces_do_not_hide_block_comment_ignores() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    for text in [
        "run({ /* adlc-lint-ignore code-from-string -- This fixture exercises trusted generated code */ a: eval(source) });",
        "{a}{/* adlc-lint-ignore code-from-string -- This fixture exercises trusted generated code */ eval(source);}",
        "title={/* adlc-lint-ignore code-from-string -- This fixture exercises trusted generated code */ a: eval(source) };",
    ] {
        let report = linter.lint(
            &[Input {
                unchanged_rename: false,
                renamed_from: None,
                path: "src/run.ts".into(),
                bytes: text.as_bytes().to_vec(),
                changed: None,
                test: false,
            }],
            &BTreeSet::new(),
            &Limits::default(),
        );
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert_eq!(report.ignores.len(), 1);
        assert!(report.ignores[0].used);
        assert_eq!(
            report.ignores[0].reason,
            "This fixture exercises trusted generated code"
        );
    }
}

#[test]
fn line_comment_reasons_keep_glob_text() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    let report = linter.lint(&[Input {
        unchanged_rename: false,
        renamed_from: None,
        path: "src/run.ts".into(),
        bytes: b"// adlc-lint-ignore code-from-string -- Files under src/**/generated contain trusted generated code\neval(source);".to_vec(),
        changed: None, test: false,
    }], &BTreeSet::new(), &Limits::default());
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert_eq!(report.ignores.len(), 1);
    assert!(report.ignores[0].used);
    assert_eq!(
        report.ignores[0].reason,
        "Files under src/**/generated contain trusted generated code"
    );
}

#[test]
fn repeated_captures_report_one_finding_but_distinct_columns_stay_distinct() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    let report = linter.lint(
        &[Input {
            unchanged_rename: false,
            renamed_from: None,
            path: "src/db.ts".into(),
            bytes:
                b"db.run(`SELECT id FROM entries WHERE first = ${first} AND second = ${second}`);"
                    .to_vec(),
            changed: None,
            test: false,
        }],
        &BTreeSet::new(),
        &Limits::default(),
    );
    assert_eq!(report.findings.len(), 1, "{:?}", report.findings);
    assert_eq!(report.findings[0].rule, "sql-built-from-values");
    let report = linter.lint(
        &[Input {
            unchanged_rename: false,
            renamed_from: None,
            path: "src/run.ts".into(),
            bytes: b"eval(first); eval(second);".to_vec(),
            changed: None,
            test: false,
        }],
        &BTreeSet::new(),
        &Limits::default(),
    );
    assert_eq!(report.findings.len(), 2);
    assert_ne!(report.findings[0].column, report.findings[1].column);
}
