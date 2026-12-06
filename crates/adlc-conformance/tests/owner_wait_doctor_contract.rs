//! Contract §8 "Planning steps": while the run waits for the owner, the exact
//! `adlc-next doctor` may run. The contract states the rule, and vectors pin the allowed
//! form and the nearby forms that stay denied.

use adlc_conformance::vectors;
use std::fs;

/// The text of a `####` section of the contract, with whitespace joined.
fn section(contract: &str, heading: &str) -> String {
    let from = contract
        .find(&format!("#### {heading}\n"))
        .unwrap_or_else(|| panic!("contract has #### {heading}"));
    let body = &contract[from + 5..];
    let to = body.find("\n#### ").map_or(body.len(), |at| at);
    body[..to].split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn contract_allows_only_the_exact_doctor_line_while_the_owner_is_awaited() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let text = section(&contract, "Planning steps");
    for say in [
        "The exact line `adlc-next doctor` may run, so the waiting agent can check its setup and tell the owner what to fix.",
        "Only spaces may separate or surround the two words.",
        "A flag, an assignment, a redirect or another command on the line is denied: `--run-base-tests` and `--run-static-checks` run repository commands.",
        "`git fetch` stays denied",
    ] {
        assert!(text.contains(say), "Planning steps must say {say}");
    }
    // The `git fetch` section keeps its rule: no form of fetch passes.
    assert!(
        section(&contract, "`git fetch`")
            .contains("The guard allows no form of `git fetch`, also not a plain one."),
        "the `git fetch` section must keep its rule"
    );
    let ids: Vec<String> = vectors::load("path-rules/tool-before.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "plan-approval-doctor-claude-code-allowed",
        "questions-doctor-opencode-allowed",
        "plan-approval-doctor-base-tests-denied",
        "plan-approval-doctor-static-checks-denied",
        "plan-approval-doctor-assignment-denied",
        "plan-approval-doctor-redirect-denied",
        "plan-approval-doctor-subfolder-denied",
        "plan-approval-doctor-then-fetch-denied",
        "plan-approval-doctor-then-approve-denied",
        "questions-doctor-tab-denied",
        "build-doctor-denied",
        "git-fetch-questions-denied",
        "git-fetch-plain-plan-claude-code-denied-names-refs",
    ] {
        let id = format!("tool-before.{id}");
        assert!(ids.contains(&id), "vector {id} must exist");
    }
}
