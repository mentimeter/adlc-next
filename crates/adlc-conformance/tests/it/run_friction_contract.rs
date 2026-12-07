//! The contract states the run rules for the premortem commit, harness spend, early approvals,
//! other hooks at turn end, `git push` and new data files, and vectors pin the guard and `stats` parts.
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

fn assert_says(contract: &str, heading: &str, texts: &[&str]) {
    let body = section(contract, heading);
    for text in texts {
        assert!(body.contains(text), "{heading} must say: {text}");
    }
}

fn ids(file: &str) -> Vec<String> {
    vectors::load(file)
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn contract_states_the_run_friction_rules() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    assert_says(
        &contract,
        "`premortem`",
        &[
            "The agent commits that file in a scoped commit form (§8) and calls `done`.",
            "While the file is untracked or changed, `done` refuses `uncommitted-changes`.",
            "An accepted harness answer appends one spend line with `model` and `family` `harness`, zero tokens and `cost_usd` `null` (§7.4). An invalid answer appends none.",
            "When the check makes no model call, the core runs it in the `done` that opened the step.",
            "When the harness subagent answers, the first reply already holds the premortem dispatch.",
            "The model call gets a reply time of its own, so it runs in the next `done`. The reply that opens the step has a `notice` that says so, and that the next `done` needs no other work.",
        ],
    );
    assert_says(
        &contract,
        "Scoped commit forms",
        &[
            "`plan-approval`, `premortem`, `test-first`",
            "A commit may add a second `-m` that holds only trailer lines",
            "it holds 1 to 8 lines, and no line is blank;",
            "each line is `Key: value`, where the key is ASCII letters, digits and `-`, and starts with a letter or a digit;",
        ],
    );
    assert_says(
        &contract,
        "Spend lines",
        &[
            "with `model` and `family` set to `harness`, `tokens_in` and `tokens_out` set to 0 and `cost_usd` set to `null`.",
            "`stats` then counts the run, and the check's cost shows as a lower bound.",
        ],
    );
    assert_says(
        &contract,
        "Rules for `done`: nudges",
        &[
            "In `plan`, `questions`, `plan-approval`, `premortem` and `test-first`, the nudge says that such a hook does not change the step's order.",
            "That nudge also names the commit that the step allows. It says that the core puts the run branch on origin after `done` and at the certificate step",
        ],
    );
    assert_says(
        &contract,
        "`git push`",
        &[
            "The agent never pushes the run branch.",
            "A narrow step, or a step with frozen files, denies `git push` in any form.",
            "The next action says when and how the run branch reaches origin: after each `done` when `publication.pushRunBranch` allows it, and at the certificate step, before `pull-request`.",
            "The next action asks the agent to end its turn when a hook asks for a push.",
        ],
    );
    assert_says(
        &contract,
        "New test files",
        &[
            "A data file that matches no `testFiles` glob and is not test data (\"Test data files\") is not a test file.",
            "so the test fails at `test-first` while the data is missing.",
            "The guard's denial of a write outside the test globs at `test-first` says so.",
        ],
    );
    assert_says(
        &contract,
        "Test data files",
        &[
            "The core reads the globs only from the config at the run base.",
            "The gate reads them only from the config at the pull request base.",
            "any change, an append too, needs an entry under `## Changed tests`.",
            "`test-first` and `base-proof` refuse a changed path that a glob matches but that is not test data, with the cause `code-changed`.",
        ],
    );
    let joined = contract.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        joined.contains(
            "An approval that the owner types before the approval request is shown approves no plan."
        ),
        "§7.1 must say that an early approval approves no plan"
    );
}

#[test]
fn vectors_pin_the_premortem_commit_the_here_document_reason_and_harness_spend() {
    let tool_before = ids("path-rules/tool-before.jsonl");
    for id in [
        "tool-before.premortem-add-answer",
        "tool-before.premortem-commit-answer",
        "tool-before.premortem-add-outside-denied",
        "tool-before.premortem-plain-commit-denied",
        "tool-before.heredoc-notes-reserved-words-named",
        "tool-before.heredoc-notes-plain-allowed",
        "tool-before.scoped-commit-trailer-message-allowed",
        "tool-before.scoped-commit-prose-second-message-denied",
        "tool-before.scoped-commit-third-message-denied",
        "tool-before.test-first-data-file-waits-for-build",
        "tool-before.plan-git-push-names-run-branch",
        "tool-before.test-first-git-push-names-run-branch",
        "tool-before.build-frozen-git-push-names-run-branch",
        "tool-before.questions-git-push-names-run-branch",
        // The earlier reason text stays a prefix of the new one.
        "tool-before.wrapper-read-only-loop-npx-approve",
    ] {
        assert!(tool_before.iter().any(|known| known == id), "missing {id}");
    }
    assert!(
        ids("run-state/stats.jsonl")
            .iter()
            .any(|id| id == "stats.harness-answer"),
        "missing stats.harness-answer"
    );
}
