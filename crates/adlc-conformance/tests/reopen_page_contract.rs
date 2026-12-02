//! The contract states the page-confirmed feedback round from chat.
use adlc_conformance::vectors;
use std::fs;

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md"))
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn the_contract_states_the_page_confirmed_feedback_round() {
    let contract = contract();
    for rule in [
        "#### Feedback rounds from chat",
        "A feedback round from chat (kind `reopen`) lets the owner reopen a finished run for a feedback round (§6)",
        "Any other field refuses `bad-request`, so the agent cannot supply a commit, a round or a pull request.",
        "Only a top-level chat can ask. A child session or a session of unknown ancestry refuses `confirmation-session`.",
        "Only the chat that asked can click. No other chat can, the holder and its ancestors included, unless it is the chat that asked.",
        "A changed bound value refuses `confirmation-stale`:",
        "under the run lock, a moved HEAD or a changed working tree.",
        "A removed item refuses `unknown-feedback-item`.",
        "The relay path does not accept this kind.",
        "the pull request head, which is the certified commit;",
        "the picked items, each with every field that the round record keeps, its full text included.",
        "Before any GitHub read, it checks that the chain's certified commit, the next round and the recorded pull request number are the ones that the page showed.",
        "The binding of the fresh values must equal the page's binding.",
        "Every refusal writes nothing. A changed bound value refuses `confirmation-stale`:",
        "The statement carries `Adlc-Actor: person` and `Adlc-Approval-Source: chat`.",
        "the request refuses `confirmation-content`.",
        "The agent's reason comes last, after the checked facts, labelled `Agent's reason (unverified)`.",
        "A round from a chat page carries `Adlc-Approval-Source: chat`, and its round record has no `remote`.",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
}
