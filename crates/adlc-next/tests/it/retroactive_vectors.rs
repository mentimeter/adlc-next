use adlc_core::retroactive::{entry, intent, owner};
use serde_json::Value;

fn vectors(name: &str) -> Vec<Value> {
    std::fs::read_to_string(format!(
        "{}/../../conformance/vectors/retroactive/{name}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect()
}

#[test]
fn entry_vectors_pass() {
    for v in vectors("entry") {
        let facts = serde_json::from_value(v["facts"].clone()).unwrap();
        let result = entry::decide(&facts);
        assert_eq!(
            result.as_ref().err().map_or("ok", |error| error.code),
            v["expect"],
            "{}",
            v["id"]
        );
        if let Err(error) = result {
            if let Some(message) = v.get("message") {
                assert_eq!(error.message, *message, "{}", v["id"]);
            }
            if let Some(next) = v.get("next") {
                assert_eq!(error.next, *next, "{}", v["id"]);
            }
        }
    }
}

#[test]
fn owner_vectors_pass() {
    for v in vectors("owner") {
        let result = owner::decide(&v["host"], "head", "topic", "2026-01-01T00:00:00Z");
        for (key, expected) in v["expect"].as_object().unwrap() {
            let actual = if ["approvers", "staleApprovers", "changesRequested"]
                .contains(&key.as_str())
            {
                Value::Array(
                    result[key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|review| review["login"].clone())
                        .collect(),
                )
            } else if key == "author" {
                result["pullRequest"]["author"].clone()
            } else if key == "pushes" {
                owner::push_line(&result, v["runner"].as_str()).map_or(Value::Null, Value::String)
            } else {
                result[key].clone()
            };
            assert_eq!(&actual, expected, "{}: {key}", v["id"]);
        }
    }
}

#[test]
fn intent_vectors_pass() {
    for v in vectors("intent") {
        let commits: Vec<intent::Commit> = serde_json::from_value(v["commits"].clone()).unwrap();
        let result = intent::decide(
            v["title"].as_str().unwrap(),
            v["body"].as_str().unwrap(),
            &commits,
        );
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            v["expect"],
            "{}",
            v["id"]
        );
    }
}
