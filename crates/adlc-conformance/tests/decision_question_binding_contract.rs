//! The contract binds an answered planner decision to its recorded answer source and to the
//! question text and options that the core showed.
use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_binds_answered_decisions_to_the_source_and_the_shown_question() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    for text in [
        "A decision's `by` must match the answer source that run state records for that answer.",
        "An answered planner decision stays bound to the question that the core showed.",
        "When the core first shows a planner question, run state keeps its text and options, outside the change folder.",
        "The core compares the kept copy with the decision's `question` in `ticket.json`.",
        "`text` and `options` of each `questions.json` entry that has the decision's id. Options keep their order.",
        "The core refuses a difference at `done` in the `questions` and `plan-approval` steps, and before it records a",
        "plan approval. The refusal names the decision and the file.",
        "the planner restores the shown question and adds a new question with a new id.",
        "At the `plan-approval` step, the core asks each `questions.json` question that has no answer before it shows a",
        "new approval request. So a question that a re-plan adds is asked as at the `questions` step.",
    ] {
        assert!(contract.contains(text), "The contract must say {text}");
    }
}
