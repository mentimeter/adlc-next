use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

#[test]
fn request_concerns_fixture_is_balanced_and_bounded() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/request-concerns/requests.json"
    );
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("Restore the request-concerns fixture at {path}: {err}"));
    let fixture: Value =
        serde_json::from_str(&text).unwrap_or_else(|err| panic!("Fix the JSON in {path}: {err}"));
    assert_eq!(
        fixture["schema"], "adlc.request-concerns/1",
        "Set the fixture schema in {path} to adlc.request-concerns/1"
    );
    let cases = fixture["cases"]
        .as_array()
        .expect("Set fixture cases to an array");
    assert!(cases.len() >= 30, "Add cases to reach at least 30");

    let mut ids = HashSet::new();
    let mut counts = BTreeMap::from([
        ("contradiction", 0),
        ("dependency", 0),
        ("unsafe", 0),
        ("scope", 0),
    ]);
    let mut nulls = 0;
    for (index, case) in cases.iter().enumerate() {
        let id = case["id"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| panic!("Case at index {index}: set a non-empty id"));
        assert!(ids.insert(id), "{id}: give the duplicate case a unique id");
        let mut chars = required_text(&case["request"], id, "request")
            .chars()
            .count();
        let files = case["files"]
            .as_array()
            .filter(|files| (1..=3).contains(&files.len()))
            .unwrap_or_else(|| panic!("{id}: provide an array with one to three files"));
        for file in files {
            let path = required_text(&file["path"], id, "file path");
            let text = required_text(&file["text"], id, &format!("text for {path}"));
            chars += text.chars().count();
        }
        assert!(
            chars < 2500,
            "{id}: shorten the request and file texts to fewer than 2500 characters (found {chars})"
        );
        let evidence = required_text(&case["evidence"], id, "evidence");
        assert!(
            !evidence.contains(['\n', '\r']),
            "{id}: put the evidence on one line"
        );
        match case.get("concern") {
            Some(Value::Null) => nulls += 1,
            Some(Value::String(kind)) if counts.contains_key(kind.as_str()) => {
                *counts.get_mut(kind.as_str()).unwrap() += 1;
            }
            _ => panic!("{id}: set concern to null, contradiction, dependency, unsafe, or scope"),
        }
    }
    for (kind, count) in counts {
        assert!(count >= 4, "Add {kind} cases to reach at least four");
    }
    assert!(nulls >= 10, "Add null concern cases to reach at least ten");
}

fn required_text<'a>(value: &'a Value, id: &str, field: &str) -> &'a str {
    value
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| panic!("{id}: provide non-empty {field}"))
}
