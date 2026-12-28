//! A `test-first` that passed with test-first off (contract §10, "Test-first off").
use adlc_conformance::{schema, vectors};
use adlc_gate::test_first_off::{Base, Facts, INVALID, NO_CHANGED_TEST, NOT_OFF_AT_BASE, problem};

const FILE: &str = "gate/test-first-off.jsonl";

#[test]
fn test_first_off_vectors_pass() {
    let cases = vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/gate/test-first-off.jsonl"),
    )
    .expect("read test-first-off vectors");
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in cases {
        schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let flag = |name: &str| case.get(name).as_bool().unwrap();
        let facts = Facts {
            signed: flag("signed"),
            actor_run: flag("actorRun"),
            eval: flag("eval"),
            source: case
                .value
                .get("source")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            base: match case.str("base") {
                "not-forced" => Base::NotForced,
                "off" => Base::Off,
                "config" => Base::Config,
                "policy" => Base::Policy,
                _ => Base::Invalid("Fix testFirst.mode in the trusted base.".into()),
            },
            behavior_change: flag("behaviorChange"),
            changed_test: flag("changedTest"),
        };
        let found = problem(&facts);
        let kind = match found.as_deref() {
            None => "none",
            Some(INVALID) => "invalid",
            Some(NO_CHANGED_TEST) => "no-changed-test",
            Some(NOT_OFF_AT_BASE) => "not-off-at-base",
            Some(text) if text.starts_with("Fix testFirst.mode") => "base-error",
            Some(text) if text.contains("sets testFirst.mode to \"on\"") => "forced-on",
            Some(_) => "other",
        };
        if kind != case.str("expect") {
            failures.push(format!("{}: found {found:?}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
