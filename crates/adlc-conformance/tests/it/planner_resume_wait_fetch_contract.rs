//! Contract §8 "Resuming the run's subagent" and "`git fetch`", and §7.2 on a turn end
//! while a dispatched subagent works: the contract states each rule, and vectors pin
//! each allowed form and the nearby forms that stay denied.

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

fn joined(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn assert_says(text: &str, heading: &str, says: &[&str]) {
    for say in says {
        assert!(text.contains(say), "{heading} must say {say}");
    }
}

/// The ids of the tool-before vectors, so each rule names a vector that pins it.
fn ids() -> Vec<String> {
    vectors::load("path-rules/tool-before.jsonl")
        .unwrap()
        .iter()
        .filter_map(|case| case.value["id"].as_str().map(str::to_string))
        .collect()
}

fn assert_vectors(ids: &[String], wanted: &[&str]) {
    for id in wanted {
        let id = format!("tool-before.{id}");
        assert!(ids.contains(&id), "vector {id} must exist");
    }
}

#[test]
fn contract_states_why_a_send_message_call_does_not_resume() {
    let heading = "Resuming the run's subagent";
    assert_says(
        &section(&contract(), heading),
        heading,
        &[
            "The arguments may also hold `notify_when_idle` set to `false`.",
            "Every other `SendMessage` call in these steps gets the step's denial.",
            "Its reason starts with ``SendMessage cannot resume `<to>` here:`` and names the first rule that fails.",
            "an argument other than `to`, `message` and `summary`, or one that is not text;",
            "Without `to`, or with a `to` longer than 128 characters, the reason says ``SendMessage cannot resume an agent here:``;",
            "a `to` that is not an agent id, such as a name with a ` [ref]` or a session;",
            "`to` is the agent id from the planner's dispatch result, not its name.",
            "A message that holds a signing action keeps the denial of \"Signing actions in messages\".",
        ],
    );
    assert_vectors(
        &ids(),
        &[
            "questions-send-message-resume-planner-notify-false-allowed",
            "plan-approval-send-message-resume-planner-notify-false-allowed",
            "questions-send-message-resume-planner-notify-true-denied-says-why",
            "questions-send-message-resume-planner-extra-argument-denied-says-why",
            "questions-send-message-resume-planner-message-not-text-denied-says-why",
            "questions-send-message-resume-planner-no-message-denied-says-why",
            "questions-send-message-no-to-denied-says-why",
            "questions-send-message-name-ref-denied-says-why",
            "questions-send-message-long-to-denied-not-echoed",
            "questions-send-message-name-not-own-denied-says-why",
            "plan-approval-send-message-main-denied-says-why",
            "questions-send-message-malformed-resume-signing-denied",
        ],
    );
}

#[test]
fn contract_states_the_one_fetch_form_that_passes_and_what_it_may_not_write() {
    let heading = "`git fetch`";
    assert_says(
        &section(&contract(), heading),
        heading,
        &[
            "The guard allows it in every step, in a form that it reads in full.",
            "A destination may not write below `refs/adlc/`, below `refs/heads/adlc/`, which mirrors it for certificate and evidence refs, or the branch that the worktree has checked out.",
            "The guard asks git for the fetch refspecs of the repository config, because a plain `git fetch` uses them:",
            "When git cannot answer, the fetch is refused.",
            "A fetch can run repository hooks and the remote helper of the remote's URL.",
            "A refused fetch names the form that passes.",
            "`GIT_FETCH_NEXT`",
        ],
    );
    assert_vectors(
        &ids(),
        &[
            "git-fetch-plain-plan-claude-code-allowed",
            "git-fetch-origin-plan-claude-code-allowed",
            "git-fetch-quiet-origin-plan-claude-code-allowed",
            "git-fetch-prune-origin-plan-claude-code-allowed",
            "git-fetch-local-branch-refspec-plan-claude-code-denied",
            "plan-log-origin-ref-allowed",
            "plan-diff-origin-ref-allowed",
        ],
    );
}

#[test]
fn contract_names_ending_the_turn_as_the_way_to_wait_for_a_subagent() {
    let contract = joined(&contract());
    assert_says(
        &contract,
        "§7.2 turn ends while a dispatch is outstanding",
        &[
            "The first such turn end nudges with `A subagent you dispatched is still working. To wait for it, end your turn now: this hook lets the next turn end pass, and the subagent's return wakes you. Do not poll it with a shell loop. When it returns, call done.`",
            "ending the turn is the agent's way to wait.",
        ],
    );
    assert_vectors(
        &ids(),
        &[
            "plan-while-loop-redirect-denied",
            "plan-until-loop-touch-denied",
            "plan-while-loop-remove-denied",
            "plan-until-loop-then-fetch-denied",
            "questions-until-loop-substitution-denied",
        ],
    );
}

#[test]
fn contract_pins_the_planning_reads_of_the_questions_step() {
    assert_vectors(
        &ids(),
        &[
            "questions-sed-print-claude-code-allowed",
            "questions-status-diff-grep-list-allowed",
            "questions-sed-in-place-claude-code-denied",
            "questions-status-diff-output-list-denied",
            "questions-status-diff-sed-in-place-list-denied",
            "questions-status-grep-redirect-list-denied",
            "questions-diff-sed-tee-list-denied",
        ],
    );
}
