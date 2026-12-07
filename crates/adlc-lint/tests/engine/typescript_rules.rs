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

/// What one linted file must give: an ignore that hides every finding, or one
/// finding and no ignore.
enum Outcome {
    Ignored {
        target: Option<usize>,
        reason: &'static str,
    },
    NotIgnored(&'static str),
}

#[test]
fn comment_ignores_follow_the_comment_syntax() {
    use Outcome::{Ignored, NotIgnored};
    const MARKUP: &str = "This fixture checks trusted server markup";
    const GENERATED: &str = "This fixture exercises trusted generated code";
    let mut rows: Vec<(String, &str, String, Outcome)> = Vec::new();
    // A JSX comment targets the next element, whatever the space after the brace.
    for opener in ["{/*", "{ /*", "{  /*"] {
        rows.push((
            format!("JSX comment after `{opener}`"),
            "src/view.tsx",
            format!("const view = <section>\n{opener} adlc-lint-ignore raw-html-prop -- {MARKUP} */}}\n<div dangerouslySetInnerHTML={{{{__html: markup}}}} />\n</section>;"),
            Ignored { target: Some(3), reason: MARKUP },
        ));
    }
    rows.push((
        "braces without comment marks".into(),
        "src/sample.ts",
        "const note = '{ adlc-lint-ignore code-from-string -- This fixture checks trusted generated code }';\neval(source);".into(),
        NotIgnored("code-from-string"),
    ));
    for prefix in ["`", "// see `"] {
        rows.push((
            format!("braced comment after `{prefix}`"),
            "src/view.tsx",
            format!("{prefix}{{/* adlc-lint-ignore raw-html-prop -- {MARKUP} */}}`\nconst view = <div dangerouslySetInnerHTML={{{{__html: markup}}}} />;"),
            NotIgnored("raw-html-prop"),
        ));
    }
    rows.push((
        "element delimiters before a braced comment".into(),
        "src/view.tsx",
        format!("const view = <div>{{/* adlc-lint-ignore raw-html-prop -- {MARKUP} */}}<span dangerouslySetInnerHTML={{{{__html: markup}}}} /></div>;"),
        Ignored { target: None, reason: MARKUP },
    ));
    rows.push((
        "block comment between attributes".into(),
        "src/view.tsx",
        format!("const view = <div\n/* adlc-lint-ignore raw-html-prop -- {MARKUP} */\ndangerouslySetInnerHTML={{{{__html: markup}}}}\n/>;"),
        Ignored { target: Some(3), reason: MARKUP },
    ));
    rows.push((
        "block comment reason before following code".into(),
        "src/run.ts",
        format!("const fixture = true; /* adlc-lint-ignore code-from-string -- {GENERATED} */ eval(source);"),
        Ignored { target: None, reason: GENERATED },
    ));
    for text in [
        format!(
            "run({{ /* adlc-lint-ignore code-from-string -- {GENERATED} */ a: eval(source) }});"
        ),
        format!("{{a}}{{/* adlc-lint-ignore code-from-string -- {GENERATED} */ eval(source);}}"),
        format!(
            "title={{/* adlc-lint-ignore code-from-string -- {GENERATED} */ a: eval(source) }};"
        ),
    ] {
        rows.push((
            format!("inline braces: {text}"),
            "src/run.ts",
            text,
            Ignored {
                target: None,
                reason: GENERATED,
            },
        ));
    }
    rows.push((
        "line comment reason with glob text".into(),
        "src/run.ts",
        "// adlc-lint-ignore code-from-string -- Files under src/**/generated contain trusted generated code\neval(source);".into(),
        Ignored {
            target: None,
            reason: "Files under src/**/generated contain trusted generated code",
        },
    ));
    let mut linter = Linter::load(vec![document()]).unwrap();
    for (row, path, text, outcome) in rows {
        let report = linter.lint(
            &[Input {
                renamed_from: None,
                path: path.into(),
                bytes: text.into_bytes(),
                changed: None,
                test: false,
            }],
            &BTreeSet::new(),
            &Limits::default(),
        );
        match outcome {
            Ignored { target, reason } => {
                assert!(report.findings.is_empty(), "{row}: {:?}", report.findings);
                assert_eq!(report.ignores.len(), 1, "{row}: {:?}", report.ignores);
                let ignore = &report.ignores[0];
                if let Some(target) = target {
                    assert_eq!(ignore.target, target, "{row}");
                }
                assert_eq!(ignore.reason, reason, "{row}");
                assert!(ignore.used, "{row}");
            }
            NotIgnored(rule) => {
                assert!(report.ignores.is_empty(), "{row}: {:?}", report.ignores);
                assert_eq!(report.findings.len(), 1, "{row}: {:?}", report.findings);
                assert_eq!(report.findings[0].rule, rule, "{row}");
            }
        }
    }
}

#[test]
fn repeated_captures_report_one_finding_but_distinct_columns_stay_distinct() {
    let mut linter = Linter::load(vec![document()]).unwrap();
    let report = linter.lint(
        &[Input {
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
