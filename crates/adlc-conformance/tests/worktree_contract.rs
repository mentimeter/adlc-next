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
        "| `ask` | Ask the owner each time: here, or new work in a worktree.",
        "| `off` | Start here. |",
        "A dirty working tree does not stop a hand-off. New work never changes the session's checkout.",
        "- HEAD is detached.",
        "The branch has an open run.",
        "| Another branch | Anything else | Unclear. The core asks the question below. |",
        "A direction inside a longer request does not count.",
        "The core makes no paid call to sort a request.",
        "This is the only change that the session checkout ever gets.",
        "When a step fails, nothing moves, the request starts here and the text names the failure.",
        "Ignored files, such as `.env` files and build output, stay behind.",
        "| `ask` | Run this request here, or as new work in its own worktree? | `Here`, `New work` |",
        "| Unclear | Is this request for the branch `<branch>`, or is it new work? | `This branch`, `New work` |",
        "While the question waits, `start` in the session refuses `worktree-choice-pending`.",
        "`git status` shows no change and no untracked file.",
        "Every commit of its HEAD is on a ref of origin.",
        "The core never takes a worktree that is not idle, and never removes a worktree.",
        "A hand-off reply has no `request`, so the adapter clears the session's saved text.",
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
    assert!(
        reply.contains("or when it asks the owner where the request runs"),
        "§8 must keep `request` with the question"
    );
}

#[test]
fn the_contract_keeps_global_attributes_out_of_core_checkout_writes() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let hand_off = section(&contract, "#### New work in a worktree", "#### Settings");
    for text in [
        "Worktree writes run the person's git, so the repository's own checkout hooks run.",
        "Worktree writes read no global or system git attributes file.",
        "So a person's `eol` or `binary` attribute cannot make a worktree file differ from its blob on one computer only.",
        "The `.gitattributes` files of the repository and the clone's `info/attributes` file still apply, to the writes and to the trusted reader alike.",
        "`the_repository_eol_rule_still_applies_whatever_the_global_attributes`",
        "`carrying_copies_the_same_files_whatever_the_global_attributes`",
    ] {
        assert!(hand_off.contains(text), "§7.1 must say {text}");
    }
    let rebase = section(
        &contract,
        "#### Move a run onto a newer base: `rebase`",
        "#### `confirm`",
    );
    for text in [
        "It runs `git reset --keep <new tip>` on the run's branch.",
        "The reset reads no global or system git attributes file, as worktree writes do",
        "So each file that it writes is its blob as the trusted reader of `done` reads it, on every computer.",
        "`the_moved_files_are_the_same_whatever_the_global_attributes`",
    ] {
        assert!(rebase.contains(text), "§7.2 must say {text}");
    }
}
