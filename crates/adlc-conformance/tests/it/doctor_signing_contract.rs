//! The contract text for doctor's signing problems and a token that cannot push.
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
fn doctor_names_signing_problems_in_place_of_ok() {
    let doctor = doctor();
    for text in [
        "**Signing problems.** Doctor prints a `git-signing: missing:` line in place of `git-signing: ok` for each signing problem that it finds.",
        "| `git-signing: missing: user.signingkey names the file <key>, which does not exist, so git cannot sign. Fix: …` | `gpg.format` is `ssh`, and `user.signingkey` names a file that does not exist. A literal key (`key::` or `ssh-`) names no file. |",
        "| `git-signing: missing: <the signer's refusal> Fix: <its next action>` | In a repository, the signer's own check of the clone's git config refuses (§9, \"Trusted git for evidence writes\"). Doctor runs the same check. |",
        "Doctor expands a leading `~/` with `HOME`.",
    ] {
        assert!(doctor.contains(text), "§7.1 doctor must say {text}");
    }
}

#[test]
fn doctor_warns_about_a_token_that_github_says_cannot_push() {
    let doctor = doctor();
    for text in [
        "| `gh-auth: warning: the token reads <owner/name>, but GitHub says it cannot push to it, … Fix: …` | The read worked, and its answer has `permissions.push` set to false. |",
        "Doctor reads `permissions.push` from the answer of the same request. When the answer has no such field, doctor cannot tell and prints the `ok` line. The `warning` line does not fail doctor.",
    ] {
        assert!(doctor.contains(text), "§7.1 doctor must say {text}");
    }
}
