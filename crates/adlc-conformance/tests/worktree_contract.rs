use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, start: &str, end: &str) -> String {
    let from = contract.find(start).expect("contract has the section");
    let to = from
        + contract[from..]
            .find(end)
            .expect("contract has the next section");
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn the_contract_states_the_worktree_hand_off_and_its_limits() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let hand_off = section(&contract, "#### New work in a worktree", "#### Settings");
    for text in [
        "The default is `reuse`.",
        "| `ask` | Start here. The core does not ask the question yet. |",
        "| `off` | Start here. |",
        "A dirty working tree does not stop a hand-off. The core never changes the session's checkout.",
        "HEAD is detached, or on a branch other than origin's default branch.",
        "The branch has an open run.",
        "`git status` shows no change and no untracked file.",
        "Every commit of its HEAD is on a ref of origin.",
        "The core never takes a worktree that is not idle, and never removes a worktree or a file.",
        "A hand-off `command` reply has no `request`, so the adapter clears the session's saved text.",
        "`cd '<path>' && opencode --prompt '/adlc-next <request>'`",
    ] {
        assert!(hand_off.contains(text), "§7.1 must say {text}");
    }
    let doctor = section(&contract, "**Worktrees.**", "**Static checks.**");
    for text in [
        "`worktrees: none made by adlc-next`",
        "Doctor never removes a worktree. The line does not fail doctor.",
    ] {
        assert!(doctor.contains(text), "doctor must say {text}");
    }
    let reply = section(
        &contract,
        "#### The `command` reply",
        "#### Session lookups",
    );
    assert!(
        reply.contains("for a hand-off to a managed worktree"),
        "§8 must leave `request` out of a hand-off"
    );
}
