//! The always-on lint core: the floor rules run whatever `packs` turns off (§11.3, "Lint
//! core"). The vectors state the findings of one pack choice in memory.

use adlc_conformance::{schema, vectors};
use adlc_packs::{lint, rule_packs};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Joins vector text. A `{"gen": n}` part adds `n` generated letters and digits, so no
/// credential-shaped string is committed. The same id always gives the same text.
fn text(id: &str, value: &Value) -> String {
    let Some(parts) = value.as_array() else {
        return value.as_str().unwrap().to_owned();
    };
    let mut state = id.bytes().fold(0xcbf29ce484222325_u64, |state, byte| {
        (state ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    let mut text = String::new();
    for part in parts {
        if let Some(literal) = part.as_str() {
            text.push_str(literal);
            continue;
        }
        let alphabet: Vec<char> = part["alphabet"]
            .as_str()
            .unwrap_or("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789")
            .chars()
            .collect();
        for _ in 0..part["gen"].as_u64().unwrap() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            text.push(alphabet[((state >> 32) % alphabet.len() as u64) as usize]);
        }
    }
    text
}

/// Every finding as `(path, line, rule)`, sorted.
fn findings(report: &adlc_lint::Report) -> Vec<(String, usize, String)> {
    let mut found: Vec<_> = report
        .findings
        .iter()
        .map(|f| (f.path.clone(), f.line, f.rule.clone()))
        .collect();
    found.sort();
    found
}

fn all_packs_off() -> rule_packs::Choice {
    rule_packs::choice(Some(&json!({"packs": {"use": []}}).to_string())).unwrap()
}

#[test]
fn lint_core_vectors_pass() {
    let file = "packs/lint-core.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    let mut failures = Vec::new();
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let id = case.value["id"].as_str().unwrap();
        let config = case.value.get("config").map(Value::to_string);
        let choice =
            rule_packs::choice(config.as_deref()).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let files: Vec<_> = case.value["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| {
                let path = file["path"].as_str().unwrap().to_owned();
                (path, text(id, &file["text"]).into_bytes(), None)
            })
            .collect();
        let report = lint::for_choice(&files, &choice).unwrap();
        let refusal = lint::failure(&report).unwrap_or_default();
        for (field, wanted) in [("refusalIncludes", true), ("refusalExcludes", false)] {
            for part in case.value[field].as_array().into_iter().flatten() {
                let part = part.as_str().unwrap();
                if refusal.contains(part) != wanted {
                    failures.push(format!("{}: {field} `{part}`: got {refusal:?}", case.at()));
                }
            }
        }
        let actual = findings(&report);
        let expected: Vec<_> = case.value["expect"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["path"].as_str().unwrap().to_owned(),
                    e["line"].as_u64().unwrap() as usize,
                    e["rule"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        if actual != expected {
            failures.push(format!("{}: got {actual:?}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_floor_rule_kind_has_an_all_packs_off_vector() {
    let cases = vectors::load("packs/lint-core.jsonl").unwrap();
    let floor = rule_packs::floor_rules().unwrap();
    let mut shown = BTreeSet::new();
    for case in &cases {
        let packs_off = case.value["config"]["packs"]["use"]
            .as_array()
            .is_some_and(|used| used.iter().all(|id| id == "accessibility"));
        if packs_off {
            for expected in case.value["expect"].as_array().unwrap() {
                let rule = expected["rule"].as_str().unwrap();
                assert!(
                    floor.contains(rule),
                    "{}: `{rule}` is not a floor rule, so it cannot run with every lint pack off",
                    case.at()
                );
                shown.insert(rule.to_owned());
            }
        }
    }
    // Each engine rule, and one rule of each kind of common rule: secrets, blanket disable
    // comments and workflow safety.
    for rule in adlc_lint::ENGINE_IDS
        .iter()
        .filter(|id| **id != "lint-incomplete")
        .chain(&[
            "secret-token-format",
            "secret-assigned-value",
            "lint-off-blanket",
            "action-not-pinned",
        ])
    {
        assert!(floor.contains(*rule), "{rule}");
        assert!(
            shown.contains(*rule),
            "add a lint-core vector that gets `{rule}` with every lint pack off"
        );
    }
}

/// Every rule vector of the common rules gives the same findings when `packs.use` is empty.
///
/// The engine's vector runner marks a file as a test by its name alone. A run asks the
/// language packs, which stay loaded when every rule pack is off. A case where the two
/// disagree is left out, and every common rule keeps at least one compared case.
#[test]
fn the_common_rule_vectors_hold_with_every_pack_off() {
    let choice = all_packs_off();
    assert!(choice.packs.is_empty());
    let floor = rule_packs::floor_rules().unwrap();
    let packs = adlc_packs::manifest::builtin().unwrap();
    let source = include_str!("../../../../conformance/vectors/lint/common.jsonl");
    let mut failures = Vec::new();
    let mut compared = BTreeSet::new();
    for line in source.lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let id = case["id"].as_str().unwrap();
        let rule = case["for"].as_str().unwrap();
        assert!(floor.contains(rule), "{id}");
        let file = case["file"].as_str().unwrap();
        let named_test = file.contains(".test.") || file.starts_with("tests/");
        if named_test != packs.iter().any(|pack| pack.is_test(file)) {
            continue;
        }
        let changed = (!case["changed"].is_null()).then(|| {
            case["changed"]
                .as_array()
                .unwrap()
                .iter()
                .map(|line| line.as_u64().unwrap() as usize)
                .collect::<BTreeSet<_>>()
        });
        let files = [(
            file.to_owned(),
            text(id, &case["text"]).into_bytes(),
            changed,
        )];
        let report = lint::for_choice(&files, &choice).unwrap();
        let actual: BTreeSet<_> = report
            .findings
            .iter()
            .map(|f| (f.rule.clone(), f.line))
            .collect();
        let expected: BTreeSet<_> = case["expect"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["rule"].as_str().unwrap().to_owned(),
                    e["line"].as_u64().unwrap() as usize,
                )
            })
            .collect();
        if actual != expected {
            failures.push(format!("{id}: expected {expected:?}, got {actual:?}"));
        }
        compared.insert(rule.to_owned());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let common: BTreeSet<_> = floor
        .iter()
        .filter(|id| !adlc_lint::ENGINE_IDS.contains(&id.as_str()))
        .cloned()
        .collect();
    assert_eq!(compared, common, "every common rule needs a compared case");
}
