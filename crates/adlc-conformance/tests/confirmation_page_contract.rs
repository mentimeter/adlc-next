//! The contract text for agent text on owner confirmation pages.
use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, from: &str, to: &str) -> String {
    let start = contract.find(from).expect("contract has the start heading");
    let end = start
        + contract[start..]
            .find(to)
            .expect("contract has the end heading");
    contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn confirmation_pages_show_agent_text_last_on_one_line() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let confirm = section(&contract, "#### `confirm`", "Prompts and records:");
    assert!(
        confirm.contains("A confirmation page shows the facts that the core checked first. Text that an agent can write comes after them, each on one line"),
        "§7.2 confirm must say that agent text comes last on one line"
    );
    let remote = section(&contract, "#### Remote run actions", "| Action | Buttons |");
    for text in [
        "**The page** starts under the fixed header \"What the click does\".",
        "The agent's reason follows them.",
        "the branch, the worktree, the question, its options and the answer.",
    ] {
        assert!(remote.contains(text), "remote run actions must say {text}");
    }
}

#[test]
fn approvals_do_not_cross_a_rebase_and_commands_name_plain_branches() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let rebase = section(
        &contract,
        "#### Move a run onto a newer base: `rebase`",
        "#### `confirm`",
    );
    assert!(
        rebase.contains("A remote `approve` decision signed before the last move does not bind"),
        "rebase must say that it voids earlier remote approvals"
    );
    let elsewhere = section(
        &contract,
        "#### Packet field: `approveElsewhere`",
        "#### Packet field: `answerElsewhere`",
    );
    assert!(
        elsewhere.contains("So the field is absent when the branch name holds a character other than a letter, a digit, `.`, `_`, `-` or `/`, or starts with `-`."),
        "approveElsewhere must name the plain branch set"
    );
    let recover = section(
        &contract,
        "Steps 3 to 5 come after the signature.",
        "When the round record cannot be read",
    );
    assert!(
        recover.contains("It completes only a statement with the `person` actor."),
        "the reopen recovery must require a person's statement"
    );
}
