//! The contract states that no path records a plan approval while a planner question has no
//! answer.
use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_records_no_approval_while_a_planner_question_has_no_answer() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("#### Plan approval\n").unwrap();
    let end = start
        + contract[start + 1..]
            .find("\n#### ")
            .expect("a section after Plan approval");
    let section = &contract[start..end];
    for text in [
        "No path records a plan approval while `questions.json` lists a planner question without an answer.",
        "the terminal, the chat, the prompt, a remote approval, express approval, eval and the human gate policy.",
        "calls `done`, so the core asks the question first.",
    ] {
        assert!(
            section.contains(text),
            "The Plan approval section must say {text}"
        );
    }
}
