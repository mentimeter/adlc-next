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
        "Without one, every form refuses, exits one and installs nothing.",
        "Every yes-or-no question reads the answer from the controlling terminal, `/dev/tty`, not from stdin.",
        "It refuses `update-stale` unless the clicked page holds the text that the bound values give.",
        "It sets `RUSTUP_TOOLCHAIN=stable` and a new `CARGO_HOME` in that folder.",
        "labelled as the agent's words that the core did not check",
        "| The core came from npm. The next action is the `npm install -g` command, for the owner's terminal | `update-npm` |",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
}

#[test]
fn the_contract_states_the_remote_core_install() {
    let contract = contract();
    for rule in [
        "| `adlc-next update --remote --run ID --target TARGET TAG [--downgrade] [--key PATH]` | The install of the release `TAG` for the Rust target `TARGET`, named by the SHA-256 of its executable. `--downgrade` allows a release older than the agent's core |",
        "It unpacks the executable and computes its SHA-256. The agent's machine never supplies this value.",
        "A branch build has no remote form.",
        "| `binary` | For `update-core` only, required: the SHA-256 of the release's executable for `target`, `sha256:` and 64 lowercase hex digits |",
        "and at most one hour later for `update-core` |",
        "A check that does not know the machine's target binds no update-core, and refuses `remote-target`.",
        "The unpacked executable must have the SHA-256 `binary`. Otherwise the decision refuses `remote-binary`.",
        "It replaces the running executable as §7.1 says, from one read of the new file. That read must have the SHA-256 `binary`. So a file that changes after a check is never installed.",
        "The install does not trust them: only the signed SHA-256 decides what is installed.",
        "#### Status field: `updateElsewhere`",
        "So the owner's latest install wins, whatever order the refs come in.",
        "A release older than the running core refuses `update-older`, unless the decision holds `downgrade: true`.",
        "| `downgrade` | For `update-core` only, optional: `true` when the owner allowed a release older than the agent's core. The file never holds `false` |",
        "or with a signed remote decision from another machine (§7.2, \"Remote decisions\").",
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
        "when the command names `update`. `adlc-next update` reads a terminal as proof of a person.",
        "`~/`, `$HOME/` and `${HOME}/` count as the home folder, quoted or not.",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
    assert!(
        !contract.contains("`adlc-next update` and `adlc-next update v<version>` stay allowed."),
        "release updates are no longer an agent form"
    );
}

#[test]
fn the_contract_does_not_read_a_program_run_as_a_write_to_the_core() {
    let contract = contract();
    for rule in [
        "- A program that a command runs is not a write target. Such a word starts a command: it is the first word of a line,",
        "or it follows a `;`, `&` or `|` operator. The word before the operator must hold no quote, backslash, `$`, redirect",
        "So `/usr/local/bin/node --version` does not name the core's folder, and `cd <repo> && adlc-next doctor` does",
        "A program word in the folder still counts when it is the executable, a link to it, or a name that starts with",
        "The same path as an argument, such as `cp x /usr/local/bin/node`, still counts.",
        "- A denial of a named write adds the part of the call that matched, after \"Updating adlc-next is reserved for the",
        "\"It names `<word>` with the writing program `<program>`.\", \"It redirects output into `<target>`.\",",
        "\"After `cd` or `pushd`, it names the core's folder or file with the writing program `<program>`.\", or \"It writes",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
}

#[test]
fn the_contract_states_a_core_older_than_the_repository() {
    let contract = contract();
    for rule in [
        "#### A core older than the repository",
        "| The core's build commit is a strict ancestor of `HEAD` | Older |",
        "A build commit that the checkout does not hold, as in a shallow clone, decides nothing.",
        "| Older | \"This core is older than the repository: <core>, <why>. The config uses unknown key <key>, which a newer core knows.\" | \"Do not remove the key.\" and the update routes |",
        "| Unknown | The original message, then \"This core may be older than the repository: <core> does not know <key>, and a newer adlc-next may. If so, do not remove the key.\" | The original next action, then the update routes |",
        "| Not older | Unchanged | Unchanged: the key is a typo |",
        "`core: older than the repository: <core>, <why>. Fix: <routes>`",
        "`start` adds the message and the next action to its reply's `notice`. The run still starts.",
        "The harness only picks the route text. Nothing here installs a core or widens what the agent may run.",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
}

#[test]
fn the_contract_names_only_claude_code_update_routes_that_exist() {
    let contract = contract();
    for rule in [
        "Under Claude Code, the `adlc_next` tool has no `confirm` action, so the next action names no page.",
        "Otherwise, the owner starts a new session in an environment that builds from main.",
        "Claude Code's question prompt does not offer a core update.",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
}

#[test]
fn the_contract_states_a_core_built_from_another_commit_than_the_run_base() {
    let contract = contract();
    for rule in [
        "#### A core built from another commit than the run's base",
        "`start` compares the core's build commit with the run's base. When they differ, it adds a notice to its reply's `notice`. The run still starts.",
        "`<order>` is `is behind`, `is ahead of` or `has diverged from`.",
        "\"For a core built from the run's base, update the core from main just before start, which bases the run on the newest main.\"",
        "A core without a build commit, a build commit that the checkout does not hold, and an eval run get no notice.",
        "A run never rebuilds or replaces its own core. Updating the core stays reserved for the owner",
        "\"For a core built from a run's base, the owner builds from main just before `start`, which bases the run on the newest main.\"",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
}
