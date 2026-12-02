use adlc_lint::{Doc, ENGINE_IDS, Input, Limits, Linter, path_ignores};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Text {
    One(String),
    Parts(Vec<Part>),
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Part {
    Literal(String),
    Generated(Generated),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Generated {
    #[serde(rename = "gen")]
    length: usize,
    alphabet: Option<String>,
}

impl Text {
    pub(super) fn joined(&self, id: &str) -> String {
        let parts = match self {
            Self::One(text) => return text.clone(),
            Self::Parts(parts) => parts,
        };
        let mut state = id.bytes().fold(0xcbf29ce484222325_u64, |state, byte| {
            (state ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
        let mut text = String::new();
        for part in parts {
            match part {
                Part::Literal(literal) => text.push_str(literal),
                Part::Generated(generated) => {
                    let alphabet: Vec<_> = generated
                        .alphabet
                        .as_deref()
                        .unwrap_or(concat!(
                            "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
                            "abcdefghijklmnopqrstuvwxyz",
                            "0123456789"
                        ))
                        .chars()
                        .collect();
                    assert!(!alphabet.is_empty(), "{id}: generated alphabet is empty");
                    for _ in 0..generated.length {
                        state = state
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        text.push(alphabet[((state >> 32) % alphabet.len() as u64) as usize]);
                    }
                }
            }
        }
        text
    }
}

#[test]
fn generated_parts_are_stable_case_seeded_and_keep_literal_parts() {
    let text: Text = serde_json::from_str(r#"["prefix:", {"gen": 64}, ":suffix"]"#).unwrap();
    let joined = text.joined("synthetic.one");
    assert_eq!(joined, text.joined("synthetic.one"));
    assert_ne!(joined, text.joined("synthetic.two"));
    let generated = joined.strip_prefix("prefix:").unwrap();
    let generated = generated.strip_suffix(":suffix").unwrap();
    assert_eq!(generated.len(), 64);
    assert!(generated.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    assert!(generated.bytes().any(|byte| byte.is_ascii_uppercase()));
    assert!(generated.bytes().any(|byte| byte.is_ascii_lowercase()));
    assert!(generated.bytes().any(|byte| byte.is_ascii_digit()));
    let literal: Text = serde_json::from_str(r#""plain text""#).unwrap();
    assert_eq!(literal.joined("synthetic.one"), "plain text");
    let parts: Text = serde_json::from_str(r#"["plain ", "parts"]"#).unwrap();
    assert_eq!(parts.joined("synthetic.one"), "plain parts");
}

#[test]
fn generated_parts_honor_custom_alphabets_lengths_and_stream_position() {
    let text: Text = serde_json::from_str(
        r#"[{"gen": 32, "alphabet": "0123456789abcdef"}, ":", {"gen": 0}, {"gen": 5, "alphabet": "é"}]"#,
    )
    .unwrap();
    let joined = text.joined("synthetic.hex");
    let (hex, suffix) = joined.split_once(':').unwrap();
    assert_eq!(hex.len(), 32);
    assert!(hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(suffix, "é".repeat(5));

    let split: Text = serde_json::from_str(r#"[{"gen": 32}, {"gen": 32}]"#).unwrap();
    let whole: Text = serde_json::from_str(r#"[{"gen": 64}]"#).unwrap();
    assert_eq!(split.joined("synthetic.one"), whole.joined("synthetic.one"));
}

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
    /// `.adlc/config.json` for its `lint.ignore` setting.
    #[serde(default)]
    config: Option<serde_json::Value>,
    /// The config is refused before any check runs.
    #[serde(default)]
    refused: bool,
    /// Text that the `fix` of every finding of this rule must contain.
    #[serde(default, rename = "fixContains")]
    fix_contains: Vec<String>,
}

pub fn check(doc: Doc, source: &str, ids: &[&str], advice: &[&str]) {
    let data: serde_json::Value = serde_json::from_str(&doc.text).unwrap();
    let schema =
        adlc_ticket::schema::Schema::parse(include_str!("../../schema/adlc.lint-1.schema.json"))
            .unwrap();
    assert!(schema.validate(&data).is_empty());
    let mut linter = Linter::load(vec![doc]).expect("all rule queries and patterns compile");
    let ids: BTreeSet<_> = ids.iter().map(|id| id.to_string()).collect();
    assert_eq!(linter.ids(), ids);
    for rule in data["rules"].as_array().unwrap() {
        let id = rule["id"].as_str().unwrap();
        assert_eq!(
            rule["severity"],
            if advice.contains(&id) {
                "advice"
            } else {
                "error"
            },
            "{id}"
        );
    }
    let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut failures = Vec::new();
    for line in source.lines() {
        let case: Case = serde_json::from_str(line).expect("valid synthetic case");
        assert_eq!(case.section, "11.3");
        assert_eq!(case.issue, 182);
        assert!(seen.insert(case.id.clone()), "duplicate {}", case.id);
        assert!(
            case.config.is_none() && !case.refused,
            "{}: rule vectors run without config; put config cases in ignores.jsonl",
            case.id
        );
        assert!(ids.contains(&case.rule), "unknown rule {}", case.rule);
        let count = counts.entry(case.rule.clone()).or_default();
        if case.expect.iter().any(|e| e.rule == case.rule) {
            count.0 += 1;
        } else {
            count.1 += 1;
        }
        let text = case.text.joined(&case.id);
        let report = linter.lint(
            &[Input {
                renamed_from: None,
                test: case.file.contains(".test.") || case.file.starts_with("tests/"),
                path: case.file,
                bytes: text.into_bytes(),
                changed: case.changed,
            }],
            &BTreeSet::new(),
            &Limits::default(),
        );
        let actual: BTreeSet<_> = report
            .findings
            .iter()
            .map(|f| Expected {
                rule: f.rule.clone(),
                line: f.line,
            })
            .collect();
        for finding in report.findings.iter().filter(|f| f.rule == case.rule) {
            for part in &case.fix_contains {
                if !finding.fix.contains(part.as_str()) {
                    failures.push(format!("{}: fix `{}` lacks `{part}`", case.id, finding.fix));
                }
            }
        }
        if actual != case.expect {
            failures.push(format!(
                "{}: expected {:?}, got {actual:?}",
                case.id, case.expect
            ));
        }
    }
    for id in &ids {
        let count = counts.get(id).expect("cases for every rule");
        assert!(count.0 >= 2 && count.1 >= 2, "{id}: {count:?}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn ignore_vectors_match_engine_behavior() {
    let mut linter = Linter::load(vec![Doc {
        source: "synthetic ignores".into(),
        text: serde_json::json!({"schema":"adlc.lint/1","rules":[{"id":"sample-call","severity":"error","message":"Check this operation.","fix":"Use checked input.","pattern":"BAD"}]}).to_string(),
        files: vec!["**".into()], grammars: vec![],
    }]).unwrap();
    for line in include_str!("../../../../conformance/vectors/lint/ignores.jsonl").lines() {
        let case: Case = serde_json::from_str(line).unwrap();
        assert_eq!(case.section, "11.3");
        assert_eq!(case.issue, 182);
        let known: BTreeSet<String> = linter
            .ids()
            .into_iter()
            .chain(ENGINE_IDS.iter().map(|id| (*id).into()))
            .chain(["inactive".into()])
            .collect();
        let config = case.config.as_ref().map(ToString::to_string);
        let checked = path_ignores(config.as_deref(), &known);
        if case.refused {
            let error = checked.expect_err(&case.id);
            assert!(
                error.message.starts_with(".adlc/config.json: lint")
                    && error.next.contains("lint.ignore"),
                "{}: {error}",
                case.id
            );
            assert!(case.expect.is_empty(), "{}", case.id);
            continue;
        }
        let checked = checked.unwrap_or_else(|e| panic!("{}: {e}", case.id));
        assert_eq!(checked.is_empty(), case.config.is_none(), "{}", case.id);
        let report = linter.lint_with(
            &[Input {
                renamed_from: None,
                path: case.file,
                bytes: case.text.joined(&case.id).into_bytes(),
                changed: case.changed,
                test: false,
            }],
            &BTreeSet::from(["inactive".into()]),
            &Limits::default(),
            &checked,
        );
        let actual: BTreeSet<_> = report
            .findings
            .into_iter()
            .map(|f| Expected {
                rule: f.rule,
                line: f.line,
            })
            .collect();
        assert_eq!(actual, case.expect, "{}", case.id);
    }
}
