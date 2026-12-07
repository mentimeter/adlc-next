//! Contract §8 states the output filters after an agent verb, the read-only forms in build
//! steps, `cargo fmt --check` as a read part, and the file tools of a refused shell write.
//! Vectors pin each allowed form and the nearby forms that stay denied.

use adlc_conformance::vectors;
use std::fs;

/// The text of a `####` section of the contract, with whitespace joined.
fn section(contract: &str, heading: &str) -> String {
    let from = contract
        .find(&format!("#### {heading}\n"))
        .unwrap_or_else(|| panic!("contract has #### {heading}"));
    let body = &contract[from + 5..];
    let to = body.find("\n#### ").map_or(body.len(), |at| at);
    body[..to].split_whitespace().collect::<Vec<_>>().join(" ")
}

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

#[test]
fn contract_states_the_output_filters_of_an_agent_verb() {
    let verbs = section(&contract(), "Agent verbs in a command list");
    for text in [
        "An output filter reads only the verb's output and no file:",
        "`head` or `tail` with only a line or byte count;",
        "`jq` with exactly one operand, the filter, and only the options of its read form",
        "`grep` with one pattern, or one or more `-e PATTERN`",
        "So `jq -i`, `jq --rawfile`, `grep -r`, `grep -f` and a filter with a file operand do not qualify;",
        "So `adlc-next next | jq . > x.json` does not qualify;",
    ] {
        assert!(
            verbs.contains(text),
            "§8 Agent verbs in a command list must say {text}"
        );
    }
}

#[test]
fn contract_states_the_read_only_forms_in_build_steps() {
    let contract = contract();
    let build = section(&contract, "Read-only forms in build steps");
    for text in [
        "In `test-first`, `build`, `static-checks` and `mutation`, the proof of \"Read-only substitutions and loops\" also accepts these forms:",
        "`which` with literal words.",
        "`env` with no word, or with only `-0` or `--null`.",
        "a subshell `( LIST )` whose commands the proof accepts",
        "`env` with any other word, such as `env cargo test`, `env A=1 ls`, `env -u HOME ls` or `env -S '…'`.",
        "a redirect after the `)`, such as `(ls) > out.txt`, and `((…))`, which is arithmetic, also with a line continuation between the two `(`;",
        "The planning steps and the other steps do not accept these forms.",
        "`cargo fmt --check` is a read part of a command list",
        "it has `--check`, before `--` or as the only word after it;",
        "So `cargo fmt` without `--check`, `--emit`, `--manifest-path` and `cargo --config … fmt` do not qualify.",
    ] {
        assert!(
            build.contains(text),
            "§8 Read-only forms in build steps must say {text}"
        );
    }
    let lists = section(&contract, "Command lists");
    for text in [
        "a read of \"Read-only forms in build steps\" without an assignment, or `cargo fmt --check`",
        "`cargo fmt && git add -- P` keep the rule for the whole line.",
    ] {
        assert!(lists.contains(text), "§8 Command lists must say {text}");
    }
    let unlisted = section(&contract, "Unlisted programs in build steps");
    assert!(
        unlisted.contains("A bare `env` is a read (\"Read-only forms in build steps\");"),
        "§8 Unlisted programs in build steps must say that a bare env is a read"
    );
}

#[test]
fn contract_states_the_file_tools_of_a_refused_shell_write() {
    let tools = section(&contract(), "File tools for a refused shell write");
    for text in [
        "the next action names that file and the file tools of the harness:",
        "Under Claude Code, it says \"To change `<path>`, use Write or Edit\".",
        "Under OpenCode, it says \"To change `<path>`, use write, edit or apply_patch\".",
        "In `questions` and `plan-approval`, it adds that the shell only reads in the step.",
        "The file is inside `mayWrite`, and not frozen or under `.git`.",
    ] {
        assert!(
            tools.contains(text),
            "§8 File tools for a refused shell write must say {text}"
        );
    }
}

#[test]
fn vectors_pin_each_form_and_the_forms_that_stay_denied() {
    let cases = vectors::load("path-rules/tool-before.jsonl").unwrap();
    let decision = |id: &str| {
        cases
            .iter()
            .find(|case| case.value["id"] == format!("tool-before.{id}"))
            .unwrap_or_else(|| panic!("missing vector tool-before.{id}"))
            .value["expect"]["decision"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for id in [
        "approval-agent-verb-jq-filter-allowed",
        "questions-agent-verb-status-jq-allowed",
        "approval-agent-verb-grep-filter-allowed",
        "build-agent-verb-jq-filter-allowed",
        "build-command-list-fmt-check-and-commit-allowed",
        "build-command-list-fmt-rustfmt-check-allowed",
        "build-which-read-allowed",
        "build-command-list-which-and-commit-allowed",
        "build-env-bare-allowed",
        "build-env-grep-allowed",
        "build-subshell-reads-allowed",
    ] {
        assert_eq!(decision(id), "allow", "tool-before.{id}");
    }
    for id in [
        "approval-agent-verb-jq-redirect-denied",
        "approval-agent-verb-jq-file-denied",
        "approval-agent-verb-jq-in-place-denied",
        "approval-agent-verb-grep-recursive-denied",
        "approval-agent-verb-jq-opencode-denied",
        "questions-shell-ticket-edit-names-write-edit",
        "approval-shell-sed-in-place-names-write-edit",
        "questions-shell-ticket-edit-opencode-names-file-tools",
        "build-shell-subshell-write-names-write-edit",
        "build-shell-subshell-frozen-write-denied",
        "build-command-list-fmt-without-check-and-commit-denied",
        "build-command-list-fmt-check-emit-denied",
        "build-command-list-fmt-check-redirect-denied",
        "build-command-list-cargo-config-fmt-denied",
        "approval-command-list-fmt-check-and-commit-denied",
        "build-env-program-denied",
        "build-env-assignment-denied",
        "build-env-split-string-denied",
        "build-subshell-write-denied",
        "build-subshell-redirect-denied",
        "build-subshell-cd-denied",
        "build-subshell-arithmetic-denied",
        "build-subshell-continued-arithmetic-denied",
        "build-substitution-continued-arithmetic-denied",
        "build-subshell-continued-arithmetic-assignment-denied",
        "build-subshell-signing-denied",
        "questions-subshell-denied",
        "questions-env-denied",
        "approval-which-denied",
        "review-subshell-denied",
    ] {
        assert_eq!(decision(id), "deny", "tool-before.{id}");
    }
}
