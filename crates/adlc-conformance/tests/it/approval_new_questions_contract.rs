//! The contract states that a planner question added at plan approval is asked, recorded and
//! linked before a new approval request, and refused without an open change request.
use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_asks_new_planner_questions_before_a_new_approval_request() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("#### Plan approval\n").unwrap();
    let end = start
        + contract[start + 1..]
            .find("\n#### ")
            .expect("a section after Plan approval");
    let section = &contract[start..end];
    for text in [
        "A re-plan after the owner chooses `change` can add a planner question to `questions.json`:",
        "The core asks each planner question without an answer before it shows a new approval request.",
        "It records the answer in `ticket.json` as at the `questions` step.",
        "The planner links the answer before the core",
        "Without an open change request, the core refuses a planner question without an answer at `plan-approval`.",
        "planner removes it, or the owner first chooses `change`.",
    ] {
        assert!(
            section.contains(text),
            "The Plan approval section must say {text}"
        );
    }
}
