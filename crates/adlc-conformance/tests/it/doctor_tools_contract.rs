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
        "For each entry of the pack's `versionChecks` (§11.1, \"Version checks\"), it runs `<program> --version`. When the program fails, the line names the entry's `missing` text and the fix names its `fix`. When the first number of the version is below `minimumMajor`, the line names `<missing> (<program> on PATH is <version>)`.",
        "For the `rust` pack, a failure names `the rustfmt component` or `the clippy component`, and the fix names `rustup component add <component>`. For the `typescript` pack, a `node` below 24 names `Node 24 or newer (node on PATH is <version>)`.",
        "It runs these `--version` probes only for a program at an absolute path outside the repository, from the program's folder, with a limit of 5 seconds. The probes and `git --version` run at the same time.",
        "It never runs a pack command.",
    ] {
        assert!(doctor.contains(text), "§7.1 doctor must say {text}");
    }
}

#[test]
fn doctor_checks_the_node_version_that_the_tests_need() {
    let doctor = doctor();
    for text in [
        "**Node version.** In a repository whose root `package.json` sets `engines.node`, doctor prints one `node` line after the pack tool lines.",
        "| `node: ok (node on PATH is <version>; the tests need Node <n> or newer (engines.node in package.json))` |",
        "| `node: warning: node on PATH is <version>, and the tests need Node <n> or newer … Fix: …` |",
        "| `node: missing: PATH holds no node, and the tests need Node <n> or newer … Fix: …` |",
        "This is the rule of the tests that run `node`: a version that the rule cannot read is too old.",
        "| `node: warning: doctor cannot read a minimum Node version from engines.node \"<value>\" in package.json … Fix: …` |",
        "A repository without `engines.node`, or with `*`, gets no line. The line never fails doctor.",
        "With `--run-base-tests` and a `node` that is too old, doctor prints a `base-tests: warning:` line before the base test run starts.",
        "The base test run still starts.",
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

#[test]
fn packs_declare_their_version_checks() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let flat = contract.split_whitespace().collect::<Vec<_>>().join(" ");
    for text in [
        "#### Version checks A pack may set `versionChecks`: tools that doctor checks with `<program> --version` (§7.1, \"Pack tools\").",
        "The Rust pack checks `rustfmt` and `cargo-clippy`. The TypeScript pack checks `node`, with `minimumMajor` 24. Only doctor reads the field; a run never runs these probes.",
    ] {
        assert!(flat.contains(text), "§11 must say {text}");
    }
}
