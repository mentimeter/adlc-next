//! The rule pack choice of `.adlc/config.json`, checked against the conformance vectors.

use adlc_conformance::{schema, vectors};
use adlc_packs::PackError;
use adlc_packs::rule_packs::{self, Choice};
use serde_json::{Value, json};

fn result(choice: Result<Choice, PackError>, evidence: bool) -> Value {
    match choice {
        Ok(choice) => {
            let mut value = json!({
                "source": choice.source.as_str(),
                "packs": choice.packs.iter().map(|pack| &pack.id).collect::<Vec<_>>(),
                "off": choice.off.iter().map(|off| &off.rule).collect::<Vec<_>>(),
            });
            if evidence {
                value["evidence"] = json!(
                    choice
                        .evidence()
                        .into_iter()
                        .map(|(name, _)| name)
                        .collect::<Vec<_>>()
                );
            }
            value
        }
        Err(error) => json!({"refused": format!("{} {}", error.message, error.next)}),
    }
}

fn matches(actual: &Value, expected: &Value) -> bool {
    match expected.get("refused") {
        Some(needle) => actual["refused"]
            .as_str()
            .is_some_and(|text| text.contains(needle.as_str().unwrap())),
        None => actual == expected,
    }
}

#[test]
fn rule_pack_vectors_pass() {
    let file = "packs/rule-packs.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    let mut failures = Vec::new();
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let text = match (case.value.get("config"), case.value.get("configText")) {
            (Some(config), _) => Some(config.to_string()),
            (None, Some(text)) => Some(text.as_str().unwrap().to_owned()),
            (None, None) => None,
        };
        let expect = &case.value["expect"];
        let actual = result(
            rule_packs::choice(text.as_deref()),
            expect.get("evidence").is_some(),
        );
        if !matches(&actual, expect) {
            failures.push(format!("{} (expect): got {actual}", case.at()));
        }
        if let Some(shape) = case.value.get("shape") {
            let actual = result(rule_packs::parse(text.as_deref()), false);
            if !matches(&actual, shape) {
                failures.push(format!("{} (shape): got {actual}", case.at()));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn evidence_names_each_pack_with_its_digest() {
    let choice = rule_packs::choice(None).unwrap();
    for ((name, value), pack) in choice.evidence().iter().zip(&choice.packs) {
        assert_eq!(*name, format!("pack:{}", pack.id));
        assert_eq!(
            *value,
            json!({
                "schema": "adlc.rule-pack/1",
                "pack": pack.id,
                "digest": pack.digest,
                "source": "recommended",
            })
        );
    }
    // The recommended set holds every built-in pack except the opt-in ones.
    let builtin = rule_packs::builtin().unwrap();
    assert_eq!(
        choice.evidence().len(),
        builtin.iter().filter(|pack| !pack.opt_in).count()
    );
    assert!(builtin.iter().any(|pack| pack.opt_in));
}

#[test]
fn the_storybook_digest_covers_the_repository_settings() {
    let config = |build: &str| {
        let mut packs = rule_packs::recommended().unwrap();
        packs.push("storybook".into());
        json!({"packs": {"use": packs, "storybook": {"build": build}}}).to_string()
    };
    let digest = |build: &str| {
        let choice = rule_packs::choice(Some(&config(build))).unwrap();
        let pack = choice.packs.iter().find(|pack| pack.id == "storybook");
        pack.unwrap().digest.clone()
    };
    let shipped = rule_packs::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "storybook")
        .unwrap()
        .digest
        .clone();
    let a = digest("npm run build-storybook");
    assert_ne!(a, shipped);
    assert_ne!(a, digest("npm run build-stories"));
    assert_eq!(a, digest("npm run build-storybook"));
    let settings = rule_packs::choice(Some(&config("npm run build-storybook")))
        .unwrap()
        .storybook
        .unwrap();
    assert_eq!(settings.build, "npm run build-storybook");
    assert_eq!(settings.test, None);
}

#[test]
fn contract_lists_every_built_in_rule_pack() {
    let contract = include_str!("../../../../docs/contract.md");
    let start = contract.find("### 11.2 Rule pack").unwrap();
    let section = &contract[start..start + contract[start..].find("#### Choosing").unwrap()];
    let listed: Vec<&str> = section
        .lines()
        .filter_map(|line| line.strip_prefix("| `"))
        .filter_map(|line| line.split_once('`').map(|(id, _)| id))
        .collect();
    let builtin: Vec<&str> = rule_packs::builtin()
        .unwrap()
        .iter()
        .map(|pack| pack.id.as_str())
        .collect();
    assert_eq!(listed, builtin);
}

#[test]
fn lint_text_runs_only_active_packs_without_their_rules_turned_off() {
    let text =
        r#"{"rules":[{"id":"keep-me","severity":"error"},{"id":"drop-me","severity":"error"}]}"#;
    let config = json!({"packs": {"use": ["accessibility", "rust-lint", "typescript-lint"],
        "off": [{"rule": "typescript-lint/sql-all-columns",
            "reason": "Our generated SQL layer already pins every selected column"}]}})
    .to_string();
    let choice = rule_packs::choice(Some(&config)).unwrap();
    // A pack without rules turned off keeps its exact bytes.
    assert_eq!(
        choice.lint_text("rust-lint", text).unwrap().as_deref(),
        Some(text)
    );
    let kept: Value = serde_json::from_str(
        &choice
            .lint_text(
                "typescript-lint",
                r#"{"rules":[{"id":"sql-all-columns"},{"id":"raw-html-prop"}]}"#,
            )
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(kept, json!({"rules": [{"id": "raw-html-prop"}]}));
    // A pack that packs.use leaves out runs no rule.
    let left_out = rule_packs::choice(Some(
        &json!({"packs": {"use": ["accessibility", "rust-lint"]}}).to_string(),
    ))
    .unwrap();
    assert_eq!(left_out.lint_text("typescript-lint", text).unwrap(), None);
    assert!(left_out.lint_text("rust-lint", text).unwrap().is_some());
}

#[test]
fn rule_off_evidence_names_the_rule_and_its_reason() {
    let reason = "Our generated SQL layer already pins every selected column";
    let config = json!({"packs": {"use": ["accessibility", "rust-lint", "typescript-lint"],
        "off": [{"rule": "typescript-lint/sql-all-columns", "reason": reason}]}})
    .to_string();
    let evidence = rule_packs::choice(Some(&config)).unwrap().evidence();
    let (name, value) = evidence.last().unwrap();
    assert_eq!(name, "rule-off:typescript-lint/sql-all-columns");
    assert_eq!(
        *value,
        json!({"schema": "adlc.rule-off/1", "rule": "typescript-lint/sql-all-columns", "reason": reason})
    );
}

#[test]
fn every_floor_rule_has_a_refusal_vector() {
    let cases = adlc_conformance::vectors::load("packs/rule-packs.jsonl").unwrap();
    let floor = rule_packs::floor_rules().unwrap();
    assert!(floor.contains("lint-off-blanket"));
    assert!(floor.contains("ignore-needs-reason"));
    assert!(floor.contains("secret-token-format"));
    for id in floor {
        assert!(
            cases
                .iter()
                .any(|case| case.value["id"] == format!("rule-packs.floor-{id}")),
            "add a rule-packs.floor-{id} vector"
        );
    }
    // No pack rule shares an id with a floor rule, so a floor refusal never hides a pack rule.
    for pack in rule_packs::builtin().unwrap() {
        assert!(pack.rules.is_disjoint(floor), "{}", pack.id);
    }
}
