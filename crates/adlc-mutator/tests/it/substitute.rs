use adlc_mutator::substitute::{Substitute, apply};
use serde_json::json;
#[test]
fn every_substitute_vector_in_order() {
    for case in adlc_conformance::vectors::load("mutator/substitute.jsonl").unwrap() {
        let spec: Substitute = serde_json::from_value(case.get("substitute").clone()).unwrap();
        assert_eq!(
            json!(apply(case.str("text"), &spec).unwrap()),
            *case.get("expect"),
            "{}",
            case.id()
        );
    }
}
#[test]
fn literal_dollar_greedy_groups_and_checked_arithmetic() {
    let sub = |pattern: &str, replacement: &str, all| Substitute {
        pattern: pattern.into(),
        replacement: replacement.into(),
        all,
    };
    assert_eq!(
        apply("2", &sub("(2)", "$$$1a${1+1}0", false)).unwrap(),
        ["$2a30"]
    );
    assert!(
        apply(
            "170141183460469231731687303715884105727",
            &sub("[0-9]+", "${0+1}", false)
        )
        .unwrap()
        .is_empty()
    );
    assert!(apply("a", &sub("(a)", "${1+1}", false)).unwrap().is_empty());
    assert!(
        apply("0 1", &sub("[0-9]+", "${0-1}", true))
            .unwrap()
            .is_empty()
    );
    assert!(apply("x", &sub("(x)", "$12", false)).is_err());
}
