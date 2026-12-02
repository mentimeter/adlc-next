//! The decision record built from run-state answers, checked against the conformance vectors.

use adlc_conformance::{schema, vectors};
use adlc_core::{decision_record, state::RunState};
use serde_json::{Value, json};

#[test]
fn decision_record_vectors_pass() {
    let file = "run-state/decision-record.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    let mut failures = Vec::new();
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let stopped = case.value.get("stopped").cloned();
        let st: RunState = serde_json::from_value(json!({
            "run": "T-1",
            "request": "Synthetic request",
            "session": "s-1",
            "open": 0,
            "status": if stopped.is_some() { "stopped" } else { "open" },
            "stopped": stopped,
            "stoppedAt": case.value.get("stoppedAt"),
            "stoppedStep": case.value.get("stoppedStep"),
            "refusedReplies": case.value.get("refusedReplies").cloned().unwrap_or(json!([])),
            "flail": {},
            "waiting_for": "agent",
            "questions": [],
            "answers": case.value["answers"],
            "planning_questions": case.value.get("planningQuestions").cloned().unwrap_or(json!({})),
            "asked": case.value.get("asked").cloned().unwrap_or(json!({})),
        }))
        .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let record = decision_record::build(&st);
        if record["run"] != "T-1" || record["decisions"] != case.value["expect"] {
            failures.push(format!("{}: got {}", case.at(), record["decisions"]));
        }
        let bytes: Value = serde_json::from_slice(&decision_record::bytes(&st)).unwrap();
        if bytes != record {
            failures.push(format!("{}: bytes differ from the record", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
