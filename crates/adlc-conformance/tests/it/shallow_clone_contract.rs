//! The contract text for a shallow clone at `start` and in doctor.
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

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

#[test]
fn start_refuses_a_shallow_clone_without_the_base_history_and_never_fetches() {
    let section = section(
        &contract(),
        "#### A shallow clone at `start`",
        "#### The run branch",
    );
    for text in [
        "`start` never fetches that history by itself, so it makes no network read for it.",
        "`start` reads `git rev-parse --is-shallow-repository` before it looks for the run base.",
        "In a shallow clone, every `git merge-base` failure refuses with `signals-diff`. The message says that the clone is shallow. The next action is `git fetch --unshallow origin`, then `start` again.",
        "A shallow clone with origin and no local ref of origin's default branch refuses in the same way.",
        "A shallow clone that holds the merge base starts as a full clone does.",
        "A full clone with origin and no local ref of origin's default branch refuses with `signals-diff`. The next action is `git fetch origin` and `git remote set-head origin --auto`, then `start` again.",
        "Without origin, a missing local ref of origin's default branch keeps `HEAD` as the run base.",
    ] {
        assert!(section.contains(text), "§9.3 must say {text}");
    }
}

#[test]
fn doctor_warns_about_a_shallow_clone_and_a_run_branch_inside_the_mirror() {
    let doctor = section(
        &contract(),
        "#### Check the setup: `adlc-next doctor`",
        "#### Shell completion",
    );
    for text in [
        "**A run branch inside the branch mirror.** When the probe chose the branch mirror (§9.1), and the current branch is `adlc` or lies under `adlc/`, doctor prints this line right after the `publication` line:",
        "`run-branch: warning: the current branch `<branch>` is inside the branch mirror refs/heads/adlc/*, where runs on this remote publish their evidence. So adlc-next start refuses on it with publication-refused. Fix: git branch -m <new name>, with a name outside adlc/`",
        "Any other probe result, or a branch outside `adlc/`, adds no `run-branch` line.",
        "**A shallow clone.** In a shallow clone, doctor prints `git-history: warning: this clone is shallow, so start can fail to find the run base. Fix: git fetch --unshallow origin`.",
        "**Origin without a base ref.** When the clone has a remote named origin but no local ref of origin's default branch, doctor prints `run-base: warning: this clone has a remote named origin, but no local ref of origin's default branch, so start refuses. Fix: git fetch origin and git remote set-head origin --auto`.",
        "It gives the same fix as the `start` refusal.",
    ] {
        assert!(doctor.contains(text), "§7.1 doctor must say {text}");
    }
}
