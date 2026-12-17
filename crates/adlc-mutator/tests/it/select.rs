use crate::support;
use adlc_mutator::{Grammar, Input, Mutator};
use serde_json::{Value, json};

/// The Rust pack's rules, with the case's `select` fields over the pack's own and `shadow` set.
fn engine(over: &Value, shadow: bool) -> Mutator {
    let mut rules: Value = serde_json::from_str(
        &std::fs::read_to_string(support::root().join("packs/rust/rules.json")).unwrap(),
    )
    .unwrap();
    if let Some(over) = over.as_object() {
        for (key, value) in over {
            if value.is_null() {
                rules["select"].as_object_mut().unwrap().remove(key);
            } else {
                rules["select"][key] = value.clone();
            }
        }
    }
    if rules["select"].is_object() {
        rules["select"]["shadow"] = json!(shadow);
    }
    let grammar = Grammar {
        name: "rust.wasm".into(),
        files: vec!["**/*.rs".into()],
        bytes: std::fs::read(support::root().join("packs/rust/rust.wasm")).unwrap(),
    };
    Mutator::load(vec![grammar], &rules.to_string()).unwrap()
}

#[test]
fn every_select_vector_keeps_exactly_its_mutants_and_shadow_runs_all() {
    let short = |m: &adlc_mutator::Mutant| m.id.trim_start_matches("src/lib.rs:").to_owned();
    for case in adlc_conformance::vectors::load("mutator/select.jsonl").unwrap() {
        let over = case.value.get("select").unwrap_or(&Value::Null);
        let lines = case
            .value
            .get("lines")
            .and_then(Value::as_array)
            .map(|lines| {
                lines
                    .iter()
                    .map(|line| line.as_u64().unwrap() as usize)
                    .collect()
            });
        let input = || Input {
            file: "src/lib.rs".into(),
            bytes: case.str("source").as_bytes().to_vec(),
            lines: lines.clone(),
        };
        // Applied: only the kept mutants stay.
        let mut applied = engine(over, false);
        let generated = applied.generate(vec![input()]).unwrap();
        let kept = applied.select(generated).mutants;
        assert!(kept.iter().all(|m| !m.shadow_kept), "{}", case.id());
        let kept = kept.iter().map(short).collect::<Vec<_>>();
        assert_eq!(json!(kept), *case.get("expect"), "{}", case.id());
        // Shadow: every generated mutant stays, and the same ones are marked.
        let mut shadow = engine(over, true);
        let generated = shadow.generate(vec![input()]).unwrap();
        let all = generated.mutants.iter().map(short).collect::<Vec<_>>();
        let out = shadow.select(generated).mutants;
        assert_eq!(
            out.iter().map(short).collect::<Vec<_>>(),
            all,
            "{}",
            case.id()
        );
        let marked = out
            .iter()
            .filter(|m| m.shadow_kept)
            .map(short)
            .collect::<Vec<_>>();
        assert_eq!(json!(marked), *case.get("expect"), "{}", case.id());
    }
}

#[test]
fn select_load_errors_name_the_fault_and_next_action() {
    let rule = |name: &str, tier: Option<u32>| {
        let mut rule = json!({"name":name,"query":"(integer_literal) @target","replacement":"0"});
        if let Some(tier) = tier {
            rule["tier"] = json!(tier);
        }
        rule
    };
    let cases = [
        (
            "has no tier",
            vec![rule("a", Some(1)), rule("b", None)],
            json!({}),
        ),
        (
            "unknown rule `c`",
            vec![rule("a", Some(1))],
            json!({"drop":["c"]}),
        ),
        (
            "unknown rule `c`",
            vec![rule("a", Some(1))],
            json!({"twins":{"rule":"c"}}),
        ),
        (
            "unknown rule `c`",
            vec![rule("a", Some(1))],
            json!({"twins":{"rule":"a","inside":["c"]}}),
        ),
        (
            "empty token",
            vec![rule("a", Some(1))],
            json!({"twins":{"rule":"a","split":[""]}}),
        ),
        ("cap must be 1", vec![rule("a", Some(1))], json!({"cap":0})),
        ("perLine", vec![rule("a", Some(1))], json!({"perline":true})),
    ];
    for (wanted, rules, select) in cases {
        let text = json!({"schema":"adlc.rules/1","rules":rules,"select":select}).to_string();
        let error = Mutator::load(vec![support::grammar("a.wasm", &["**/*.rs"])], &text)
            .err()
            .unwrap_or_else(|| panic!("must refuse {select}"));
        assert!(
            error.message.contains(wanted) || error.message.contains("unknown field"),
            "{wanted}: {error}"
        );
        assert!(!error.next.trim().is_empty());
    }
}

#[test]
fn without_select_every_generated_mutant_stays() {
    let mut engine = engine(&Value::Null, false);
    let all = engine.generate(vec![support::input()]).unwrap();
    let mut plain = Mutator::load(vec![support::grammar("rust.wasm", &["**/*.rs"])], &{
        let mut rules: Value = serde_json::from_str(
            &std::fs::read_to_string(support::root().join("packs/rust/rules.json")).unwrap(),
        )
        .unwrap();
        rules.as_object_mut().unwrap().remove("select");
        rules.to_string()
    })
    .unwrap();
    let generated = plain.generate(vec![support::input()]).unwrap();
    let count = generated.mutants.len();
    assert_eq!(count, all.mutants.len());
    assert_eq!(plain.select(generated).mutants.len(), count);
}
