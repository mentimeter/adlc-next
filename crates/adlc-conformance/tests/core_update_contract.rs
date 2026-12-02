//! The contract states the owner-only core update: the page-confirmed install and the guard's denials.
use adlc_conformance::vectors;
use std::fs;

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md"))
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn the_contract_states_the_page_confirmed_core_install() {
    let contract = contract();
    for rule in [
        "Core installs (kind `update-core`, §7.1 \"Update the core\"):",
        "Only the page confirms. The agent cannot relay a chat go-ahead for this kind.",
        "The confirmation binds every value that the page shows.",
        "For `main`, it builds exactly the shown commit, even if `main` moved.",
        "The download's SHA-256 must also equal the one on the page.",
        "A doctor failure refuses `update-doctor-failed`. It says that the new core is installed",
        "A second install of the same binary refuses while the lock is held, and changes nothing.",
        "Nothing restarts on its own. A restart of one child session does not reload the plugin or other instances.",
        "| The core came from npm. The next action is the `npm install -g` command, for the owner's terminal | `update-npm` |",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
}

#[test]
fn the_contract_reserves_every_agent_update_form() {
    let contract = contract();
    for rule in [
        "This holds with or without an open run, for shell calls and for command-like arguments of unmapped tools.",
        "`adlc-next update` with any arguments, a release tag included.",
        "`cargo install` that names `adlc-core` or the core's repository.",
        "The denial says \"Updating adlc-next is reserved for the owner.\"",
        "`adlc-next update --help` and `adlc-next help update` stay allowed.",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
    assert!(
        !contract.contains("`adlc-next update` and `adlc-next update v<version>` stay allowed."),
        "release updates are no longer an agent form"
    );
}
