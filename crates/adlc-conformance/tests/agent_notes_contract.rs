use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_states_where_agents_keep_notes() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let from = contract
        .find("#### Agent notes")
        .expect("contract has #### Agent notes");
    let to = from
        + contract[from..]
            .find("#### The signing check")
            .expect("#### The signing check follows #### Agent notes");
    let rule = contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "The guard denies every write outside the repository.",
        "This includes the system temp folder and a harness's own scratch folder.",
        "a folder that the owner lists under `harnessOwned` in `.adlc/config.json`. Every step may write it.",
        "A `..` part or a link that leads out of the folder gets the normal rules for its real place.",
        "The denial of a write outside the repository names these places in its next action.",
        "A later change to the config in the worktree has no effect.",
        "Its first part is a plain name without a wildcard, and it is not `.git` or `.adlc`.",
    ] {
        assert!(rule.contains(text), "§8 Agent notes must say {text}");
    }

    let ids: Vec<String> = vectors::load("path-rules/tool-before.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect();
    for id in [
        "tool-before.notes-in-temp-folder-denied",
        "tool-before.notes-in-home-folder-denied",
        "tool-before.notes-shell-append-to-temp-denied",
        "tool-before.notes-in-harness-owned-folder-allowed",
        "tool-before.notes-shell-append-in-harness-owned-folder-allowed",
        "tool-before.notes-dot-dot-out-of-harness-owned-denied",
        "tool-before.notes-dot-dot-out-of-repo-denied",
        "tool-before.notes-symlink-in-harness-owned-to-frozen-denied",
        "tool-before.notes-symlink-in-harness-owned-out-of-repo-denied",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}
