//! The run's `step-table.json` binding, checked against the conformance vectors.

use adlc_conformance::{schema, vectors};
use adlc_core::steps::{self, StepTable};
use serde_json::Value;

fn table(name: &str) -> StepTable {
    match name {
        "builtin" => steps::builtin(),
        "planning" => steps::planning(),
        "stubs" => steps::stubs(),
        "signals-fixture" => steps::signals_fixture(),
        "build-steps" => steps::build_steps(),
        other => panic!("add the `{other}` step table to this runner"),
    }
}

#[test]
fn step_table_vectors_pass() {
    let file = "run-state/step-table.jsonl";
    let cases = vectors::load(file).unwrap();
    assert!(!cases.is_empty(), "add vectors to {file}");
    let root = std::env::temp_dir().join(format!("adlc-step-table-{}", std::process::id()));
    let mut failures = Vec::new();
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let dir = root.join(case.id());
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(saved) = case.value.get("saved").and_then(Value::as_str) {
            std::fs::write(dir.join("step-table.json"), saved).unwrap();
        }
        if let Some(name) = case.value.get("boundBy").and_then(Value::as_str) {
            table(name).bind(&dir).unwrap();
        }
        let result = table(case.str("table")).check_binding(&dir);
        let code = result
            .as_ref()
            .err()
            .map_or("accept", |refusal| refusal.code);
        if code != case.str("expect") {
            failures.push(format!("{}: got {code}", case.at()));
            continue;
        }
        if let (Err(refusal), Some(message)) = (&result, case.value.get("message"))
            && refusal.message != *message
        {
            failures.push(format!("{}: message {:?}", case.at(), refusal.message));
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
