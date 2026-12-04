//! The contract text for doctor's git version, tool versions, no-origin and outside-repository lines.
use adlc_conformance::vectors;
use std::fs;

fn doctor() -> String {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("#### Check the setup: `adlc-next doctor`")
        .expect("contract has the doctor heading");
    let end = start
        + contract[start..]
            .find("#### Shell completion")
            .expect("contract has the next heading");
    contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn doctor_names_the_git_version_and_requires_2_39() {
    let doctor = doctor();
    for text in [
        "**Git version.** Doctor prints one `git` line after the `curl` line. It runs `git --version`, with a limit of 5 seconds. In a repository, it runs the trusted git that the core runs (§7.3, trusted programs).",
        "| `git: <version>` | Git is 2.39 or later. |",
        "| `git: missing: git <version> is older than 2.39, … Fix: install git 2.39 or later …` | Git is older. `git patch-id --verbatim` needs 2.39. |",
        "| `git: missing: doctor found no trusted git on PATH, or git --version did not answer within 5 seconds. Fix: …` | Git did not answer. |",
    ] {
        assert!(doctor.contains(text), "§7.1 doctor must say {text}");
    }
}

#[test]
fn doctor_checks_the_rust_components_and_the_node_version() {
    let doctor = doctor();
    for text in [
        "For the `rust` pack, it runs `rustfmt --version` and `cargo-clippy --version`. When one fails, the line names `the rustfmt component` or `the clippy component`, and the fix names `rustup component add <component>`.",
        "For the `typescript` pack, it runs `node --version`. When the major version is below 24, the line names `Node 24 or newer (node on PATH is <version>)`.",
        "It runs these `--version` probes only for a program at an absolute path outside the repository, from the program's folder, with a limit of 5 seconds. The probes and `git --version` run at the same time.",
        "It never runs a pack command.",
    ] {
        assert!(doctor.contains(text), "§7.1 doctor must say {text}");
    }
}

#[test]
fn doctor_warns_without_origin_and_outside_a_repository() {
    let doctor = doctor();
    for text in [
        "**No origin.** When the publication probe finds no origin, doctor prints this line right after the `publication` line:",
        "`origin: warning: this clone has no remote named origin, so a run cannot publish its evidence and the pull request step refuses. Fix: git remote add origin <url of the GitHub repository>, then git fetch origin and git remote set-head origin --auto`",
        "**Outside a repository.** Outside a git repository, doctor prints this line in place of the repository checks:",
        "`repository: skipped: doctor runs outside a git repository, so it skipped the repository checks (run-documents, publication, pack-tools, static-check and the others). Fix: run adlc-next doctor again from inside the repository that runs will change`",
    ] {
        assert!(doctor.contains(text), "§7.1 doctor must say {text}");
    }
}
