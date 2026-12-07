//! The contract states when the personal-settings scan accepts a `git -C` writer in a separate repository.
//! The behaviour is pinned in `crates/adlc-paths/tests/it/separate_repository_settings_scan.rs` and
//! `crates/adlc-core/tests/it/tool_before.rs`.

use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_states_the_separate_repository_proof() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("The personal-settings scan runs even without an open run.")
        .expect("contract has the personal-settings scan rule");
    let end = start
        + contract[start..]
            .find("#### `git restore` and `git checkout`")
            .expect("contract has the git restore section");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "a named `git -C` write whose folder is outside the worktree, missing, unreadable, or inside a nested or bare repository.",
        "The scan accepts a `git -C` writer in a separate repository outside the worktree",
        "without running git, that git writes below the `-C` folder alone",
        "The line holds only plain `git` commands, with no environment assignments.",
        "It is not inside the worktree, and the worktree is not inside it.",
        "A `.git` file, a symbolic link and a linked worktree are not accepted.",
        "Any other key, an include and a continued value stay unproven.",
        "The hooks folder holds only `*.sample` files.",
        "A repository whose worktree holds the settings file is a named write.",
    ] {
        assert!(
            section.contains(text),
            "the settings scan rule must say {text}"
        );
    }
    for key in [
        "core.worktree",
        "core.hooksPath",
        "core.fsmonitor",
        "filter.",
        "include.path",
    ] {
        assert!(
            !section.contains(&format!("`{key}")),
            "the accepted config keys must not list {key}"
        );
    }
}
