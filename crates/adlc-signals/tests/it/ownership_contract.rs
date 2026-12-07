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

#[test]
fn contract_states_the_ownership_only_rules() {
    let contract = contract();
    for text in [
        "| `ownership-change` | `plan-approval`.",
        "#### Ownership-only changes",
        "A person still approves the plan, through the human gate `ownershipChange` (§12).",
        "`second-opinion` does not run for `ownership-change`.",
        "It is a full trust-root change:\n`second-opinion` runs.",
        "| `ownershipChange` | Plan approval for `ownership-change`",
        "`ownership-change` maps to `ownershipChange`.",
        "`ownershipChange` can reach `policy` only when `.adlc/config.json` names it with that value and the effective `max`\n  is `autonomous`.",
        "An organisation policy value of `policy` gives `grant`.",
    ] {
        assert!(contract.contains(text), "the contract must say {text}");
    }
}
