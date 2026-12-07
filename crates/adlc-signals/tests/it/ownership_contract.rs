//! The contract states the ownership-only rules and shows the exact "Why a person
//! decides" block that the core writes (contract §5, "Ownership-only changes").
use adlc_conformance::vectors;
use adlc_signals::SignalId;
use adlc_signals::gates::why_person;
use std::fs;

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

#[test]
fn contract_shows_the_block_that_the_core_writes() {
    let contract = contract();
    let block = why_person(&[SignalId::OwnershipChange]).unwrap();
    assert!(
        contract.contains(&format!("```text\n{block}\n```")),
        "§5 must show the exact block:\n{block}"
    );
}
