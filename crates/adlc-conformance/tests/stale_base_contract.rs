use adlc_conformance::vectors;
use std::fs;

#[test]
fn publication_contract_states_the_stale_base_check_at_start() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("### 9.3 Signing").expect("contract has §9.3");
    let end = contract
        .find("### 9.4 Raw evidence")
        .expect("contract has §9.4");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "#### A stale default branch at `start`",
        "`start` makes no other network read for this check.",
        "`start` refuses with `stale-base`.",
        "Its next action is `git fetch origin`, then `start` again.",
        "`start` never moves the run base to origin's tip by itself.",
        "The reply's `notice` says that the base may be stale and names `git fetch origin`.",
    ] {
        assert!(section.contains(text), "§9.3 must say {text}");
    }
}
