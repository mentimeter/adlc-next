//! Runs `conformance/vectors/planning/settle-question.jsonl`: when the settle question shows
//! before a plan approval request, and which answer the next approval records.
use adlc_conformance::{schema, vectors};
use adlc_core::settle_question::{self, Entry};
use adlc_core::state::{Answer, AnswerBy};

const FILE: &str = "planning/settle-question.jsonl";

#[test]
fn settle_question_vectors_pass() {
    let cases = vectors::load(FILE).unwrap();
    assert!(!cases.is_empty(), "add vectors to {FILE}");
    let mut failures = Vec::new();
    for case in &cases {
        schema::check_vector(FILE, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let chain: Vec<Entry> = case.value["chain"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|step| match step.as_str().unwrap() {
                "review" => Some(Entry::Review),
                "plan-approval" => Some(Entry::Approval { settled: false }),
                "plan-approval+settle" => Some(Entry::Approval { settled: true }),
                "base-move" => Some(Entry::BaseMove),
                _ => None,
            })
            .collect();
        let answers: Vec<Answer> = case.value["answer"]
            .as_str()
            .map(|text| Answer {
                question: settle_question::QUESTION.into(),
                text: text.into(),
                reply: None,
                by: AnswerBy::Owner,
                at: 1,
            })
            .into_iter()
            .collect();
        let ask = settle_question::due(&chain, !answers.is_empty());
        let records = settle_question::pending_answer(&chain, &answers).map_or("none", |answer| {
            settle_question::evidence_value(&answer.text)
        });
        if ask != case.value["expect"]["ask"] || records != case.value["expect"]["records"] {
            failures.push(format!("{}: got ask {ask}, records {records}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
