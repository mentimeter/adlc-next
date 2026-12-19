//! The test-first commit that a move record names (contract §10, "A move onto a newer base").
use adlc_conformance::{schema, vectors};
use adlc_gate::base_move::test_first_problem;

const FILE: &str = "gate/base-move.jsonl";

#[test]
fn base_move_vectors_pass() {
    let cases = vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/gate/base-move.jsonl"),
    )
    .expect("read base-move vectors");
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in cases {
        schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let before: Vec<(&str, bool, &str)> = case
            .get("before")
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["step"].as_str().unwrap(),
                    s["pass"].as_bool().unwrap(),
                    s["commit"].as_str().unwrap(),
                )
            })
            .collect();
        let named = case.value.get("testFirst").and_then(|v| v.as_str());
        let holds = test_first_problem(&before, named).is_none();
        if Some(holds) != case.get("expect").as_bool() {
            failures.push(format!("{}: holds is {holds}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
