//! Contract §8 states that a command substitution that starts an assignment in the first
//! word of a line forms no agent verb, so a timing wrapper such as `s=$(date +%s)` does not
//! make the guard read the verb `start`. Vectors pin that reading, and the timing parts with
//! no state that may come before or after an agent verb in the plan step, with the nearby
//! forms that stay denied.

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

#[test]
fn contract_states_that_a_leading_assignment_substitution_forms_no_verb() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let heading = "The Claude Code adapter";
    let text = section(&contract, heading);
    for says in [
        "One expansion forms no word: a command substitution that starts the value of an assignment in the first word of the line, such as `s=$(date +%s); adlc-next doctor`.",
        "The words inside the substitution and a later expansion, such as `$s`, still count.",
    ] {
        assert!(text.contains(says), "§8 {heading} must say {says}");
    }
}

#[test]
fn the_claude_code_vector_reads_the_real_verb() {
    let case = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .into_iter()
        .find(|case| case.value["id"] == "claude-code.agent-verb-after-timing-assignment")
        .expect("vector claude-code.agent-verb-after-timing-assignment");
    let steps = case.value["steps"].as_array().unwrap();
    let step = |command: &str| {
        steps
            .iter()
            .find(|step| step["input"]["tool_input"]["command"] == command)
            .unwrap_or_else(|| panic!("no step runs {command}"))["expect"]
            .clone()
    };
    assert_eq!(
        step("s=$(date +%s); adlc-next doctor")["output"],
        "silent",
        "a timing assignment before a command that is no agent verb names no verb"
    );
    let status = step("s=$(date +%s); adlc-next status");
    assert_eq!(status["output"], "deny");
    assert!(
        status["includes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|text| text == "verb `status`"),
        "the refusal names the real verb"
    );
    for command in [
        "s=$(printf st)art; adlc-next $s",
        "adlc-next --run s=$(printf ' st%s' art)",
        "adlc-next --run ';'s=$(printf ' st%s' art)",
    ] {
        assert_eq!(step(command)["output"], "deny", "{command}");
    }
}

#[test]
fn vectors_pin_the_plan_step_timing_parts_and_the_forms_that_stay_denied() {
    let cases = vectors::load("path-rules/tool-before.jsonl").unwrap();
    let decision = |id: &str| {
        cases
            .iter()
            .find(|case| case.value["id"] == id)
            .unwrap_or_else(|| panic!("missing vector {id}"))
            .value["expect"]["decision"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for id in [
        "tool-before.plan-date-then-agent-verb-then-echo-allowed",
        "tool-before.plan-date-then-agent-verb-allowed",
        "tool-before.plan-echo-then-agent-verb-allowed",
        "tool-before.plan-agent-verb-then-date-allowed",
    ] {
        assert_eq!(decision(id), "allow", "{id}");
    }
    for id in [
        "tool-before.plan-date-joined-reference-then-agent-verb-denied",
        "tool-before.plan-agent-verb-then-date-reference-denied",
        "tool-before.plan-agent-verb-then-date-reference-option-denied",
        "tool-before.plan-agent-verb-then-date-reference-word-denied",
        "tool-before.plan-date-file-then-agent-verb-denied",
        "tool-before.plan-agent-verb-then-date-file-denied",
        "tool-before.plan-date-redirect-then-agent-verb-denied",
        "tool-before.plan-agent-verb-then-echo-redirect-denied",
        "tool-before.plan-assignment-then-agent-verb-denied",
        "tool-before.plan-agent-verb-then-assignment-denied",
        "tool-before.plan-timing-substitution-then-agent-verb-denied",
        "tool-before.plan-substitution-then-agent-verb-denied",
        "tool-before.plan-agent-verb-then-substitution-denied",
        "tool-before.plan-agent-verb-then-expansion-denied",
        "tool-before.plan-backslash-then-agent-verb-denied",
        "tool-before.plan-agent-verb-then-backslash-denied",
        "tool-before.opencode-plan-date-then-agent-verb-then-echo-denied",
    ] {
        assert_eq!(decision(id), "deny", "{id}");
    }
}
