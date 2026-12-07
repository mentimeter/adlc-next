use adlc_conformance::vectors;
use std::fs;

#[test]
fn signing_contract_states_the_evidence_write_boundary_and_its_limits() {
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
        "#### Trusted git for evidence writes",
        "Local evidence writes use trusted git with its filtered PATH",
        "They do not use git from the clone.",
        "`hash-object -w`, `mktree`, `commit-tree`, `update-ref`",
        "disables config-defined hooks (`hook.<name>`) from every config scope",
        "so clone config still overrides global config",
        "No other key from system or global config reaches the write.",
        "before a signed write, trusted git refuses these keys in clone-local or worktree config, including included config files:",
        "`gpg.program` and `gpg.<format>.program`, when the value is a path.",
        "`gpg.ssh.defaultKeyCommand`, with any value.",
        "remove it with `git config --local --unset-all <key>`",
        "A signing program from global or system config runs.",
        "A bare program name in any scope resolves on the filtered PATH.",
    ] {
        assert!(section.contains(text), "§9.3 must say {text}");
    }
    assert!(
        !section.contains("also when clone-local config names it"),
        "§9.3 must not let a clone-local signing program path run in a signed write"
    );
    let rest = contract[end..]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        !rest.contains("Local evidence writes in `git.rs` and `sign.rs` still use git from PATH"),
        "§9.4 limits must not list trusted evidence writes as missing"
    );
}
