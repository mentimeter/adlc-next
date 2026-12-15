//! The rules that match a specialty to a request (contract §11.2, "Specialties").
use adlc_packs::specialty::{RuleMatch, parse};
use serde_json::{Value, json};

#[test]
fn specialty_vectors_pass() {
    let file = "packs/specialties.jsonl";
    let cases = adlc_conformance::vectors::load(file).unwrap();
    assert!(cases.len() >= 10, "add vectors to {file}");
    let mut failures = Vec::new();
    for case in &cases {
        let v = &case.value;
        adlc_conformance::schema::check_vector(file, v)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let mut block = v["specialty"].clone();
        block["description"] = json!("Synthetic specialty.");
        block["brief"] = json!("guide.md");
        let specialty = parse(&block, &|_, _| Ok("# Guide\n".into()))
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let actual = match specialty.rule_match(v["request"].as_str().unwrap()) {
            Some(RuleMatch::Host(host)) => json!({"match": "host", "value": host}),
            Some(RuleMatch::Word(word)) => json!({"match": "word", "value": word}),
            None => json!({"match": Value::Null}),
        };
        if actual != v["expect"] {
            failures.push(format!("{}: got {actual}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
