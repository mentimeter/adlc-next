use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_lists_every_working_tree_reader_and_trusted_discovery() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("### 7.3 Modes of the binary")
        .expect("contract has §7.3");
    let end = contract
        .find("### 7.4 Handoffs")
        .expect("contract has §7.4");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "#### Clone config in working-tree readers",
        "| Clean check | [`statements.rs`](../crates/adlc-core/src/statements.rs) |",
        "| Ignore baseline | [`ignore_baseline.rs`](../crates/adlc-core/src/ignore_baseline.rs) |",
        "| Signal diff | [`diff.rs`](../crates/adlc-signals/src/diff.rs) |",
        "| Review snapshot | [`snapshot.rs`](../crates/adlc-review/src/snapshot.rs) |",
        "| Change pack | [`changes.rs`](../crates/adlc-packs/src/changes.rs) |",
        "hook files and `core.fsmonitor`",
        "ignore a `core.excludesFile` from clone config",
        "#### Repository discovery",
        "so a `core.worktree` in clone config does not move it",
    ] {
        assert!(section.contains(text), "§7.3 must say {text}");
    }
    for stale in [
        "still read the working tree with PATH git",
        "also uses PATH git and follows `core.worktree`",
        "trusted git and filtered clone config for review snapshots",
    ] {
        assert!(
            !section.contains(stale),
            "§7.3 known limits must not say {stale}"
        );
    }
}
