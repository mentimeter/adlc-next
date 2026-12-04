use adlc_conformance::vectors;
use std::fs;

#[test]
fn publication_contract_states_the_stale_base_check_at_start() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("### 9.3 Signing").expect("contract has §9.3");
    let end = contract
        .find("### 9.4 Raw evidence")
        .expect("contract has §9.4");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "#### A stale default branch at `start`",
        "`start` makes no other network read for this check.",
        "`start` refuses with `stale-base`.",
        "Its next action is `git fetch origin`, then `start` again.",
        "`start` never moves the run base to origin's tip by itself.",
        "The reply's `notice` says that the base may be stale and names `git fetch origin`.",
        "When the probe reads origin, the local ref must be in the history of origin's tip. Otherwise `start` refuses with `stale-base`. A tip that the clone does not hold counts as a mismatch.",
    ] {
        assert!(section.contains(text), "§9.3 must say {text}");
    }
}

#[test]
fn publication_contract_states_the_run_branch_base_refusal_at_start() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("#### A run base that is the run branch")
        .expect("contract has the run branch base subsection");
    let end = contract[start..]
        .find("#### The run branch\n")
        .map(|at| start + at)
        .expect("subsection ends before the run branch subsection");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "`start` reads origin's default branch with `ls-remote --symref`. It refuses with `base-is-run-branch` unless origin names the run branch as its default branch.",
        "reads origin's default branch with `git ls-remote --symref origin HEAD`.",
        "`git remote set-branches --add origin <default>`, `git fetch origin <default>` and `git remote set-head origin --auto`, then `start` again.",
        "it names `git remote set-branches origin '*'`.",
        "A clone that tracks every branch is not refused",
        "In a shallow clone, the fetch adds `--unshallow`.",
        "`git fetch --unshallow origin` alone does not fix this refusal.",
    ] {
        assert!(section.contains(text), "the subsection must say {text}");
    }
}
