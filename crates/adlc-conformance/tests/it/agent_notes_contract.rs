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
        "This includes the system temp folder and every scratch folder except the harness's scratchpad (below).",
        "a folder that the owner lists under `harnessOwned` in `.adlc/config.json`. Every step may write it.",
        "A `..` part or a link that leads out of the folder gets the normal rules for its real place.",
        "The denial of a write outside the repository names these places in its next action.",
        "A later change to the config in the worktree has no effect.",
        "Its first part is a plain name without a wildcard, and it is not `.git` or `.adlc`.",
        "The harness names it, in the `scratchpad` field of `tool-before`.",
        "When the request names none, as OpenCode's does, the core names a folder for the session, but only for a session that an open run governs:",
        "The core creates both folders with mode `0700`.",
        "No config file, tool argument or environment variable names it.",
        "the folder exists as a real folder, not a link, and other users cannot write it;",
        "the folder does not hold the repository, and the repository does not hold it;",
        "a link or hard link made in the folder, and a removal or move of a path in it;",
        "A shell line whose writes the guard cannot find stays denied when it saves its output in the scratchpad,",
        "The next action of that denial names the scratchpad folder and the file tools.",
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
        "tool-before.notes-scratchpad-write-allowed",
        "tool-before.notes-scratchpad-unnamed-denied",
        "tool-before.notes-scratchpad-other-folder-denied",
        "tool-before.notes-scratchpad-dot-dot-to-other-denied",
        "tool-before.notes-scratchpad-symlink-folder-out-denied",
        "tool-before.notes-scratchpad-make-symlink-out-denied",
        "tool-before.notes-scratchpad-make-hard-link-denied",
        "tool-before.notes-scratchpad-folder-link-not-used",
        "tool-before.notes-scratchpad-unknown-program-output-denied",
        "tool-before.notes-scratchpad-unknown-program-tee-denied",
        "tool-before.notes-scratchpad-unknown-program-link-out-denied",
        "tool-before.notes-scratchpad-unknown-program-worktree-denied",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}
