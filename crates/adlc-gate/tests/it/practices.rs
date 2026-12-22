//! The rule of `measure.gate` (contract §10, "Practices at the gate").
use adlc_conformance::{schema, vectors};
use adlc_gate::practices::{Action, Coverage, judge};
use adlc_packs::external::Gate;

const FILE: &str = "gate/practices.jsonl";

#[test]
fn practice_gate_vectors_pass() {
    let cases = vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/gate/practices.jsonl"),
    )
    .expect("read practice gate vectors");
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in cases {
        schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let gate = match case.get("gate").as_str().unwrap() {
            "advisory" => Gate::Advisory,
            _ => Gate::Require,
        };
        let coverage = match case.get("coverage").as_str().unwrap() {
            "covered" => Coverage::Covered,
            "no-statement" => Coverage::NoStatement,
            "not-passed" => Coverage::NotPassed,
            "older-tree" => Coverage::OlderTree,
            "stale-pack" => Coverage::StalePack,
            "unreadable" => Coverage::Unreadable("synthetic".into()),
            _ => Coverage::Integrity("synthetic".into()),
        };
        let got = judge(gate, case.get("applies").as_bool().unwrap(), &coverage);
        let want = match case.get("expect").as_str().unwrap() {
            "nothing" => Action::Nothing,
            "notice" => Action::Notice,
            _ => Action::Finding,
        };
        if got != want {
            failures.push(format!("{}: got {got:?}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
