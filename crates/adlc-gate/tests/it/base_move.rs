//! The test-first commit and the no-test proof that a move record names (contract §10, "A move onto a newer base").
use adlc_conformance::{schema, vectors};
use adlc_gate::base_move::{Before, test_first_problem};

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
        let before: Vec<Before<'_>> = case
            .get("before")
            .as_array()
            .unwrap()
            .iter()
            .map(|s| Before {
                step: s["step"].as_str().unwrap(),
                passed: s["pass"].as_bool().unwrap(),
                commit: s["commit"].as_str().unwrap(),
                proof: s["proof"].as_str(),
            })
            .collect();
        let named = case.value.get("testFirst").and_then(|v| v.as_str());
        let no_test_proof = case.value.get("noTestProof").and_then(|v| v.as_bool()) == Some(true);
        let holds = test_first_problem(&before, named, no_test_proof).is_none();
        if Some(holds) != case.get("expect").as_bool() {
            failures.push(format!("{}: holds is {holds}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
