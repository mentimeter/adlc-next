//! The run's `step-table.json` binding, checked against the conformance vectors.

use adlc_conformance::{schema, vectors};
use adlc_core::steps::{self, StepTable};
use serde_json::{Value, json};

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
    let root = adlc_conformance::fixture::Scratch::temp("adlc-step-table");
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
        if case.value.get("without").is_some() || case.value.get("changedBind").is_some() {
            let path = dir.join("step-table.json");
            let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            if let Some(id) = case.value.get("without").and_then(Value::as_str) {
                saved["steps"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|step| step != id);
                saved["binds"].as_object_mut().unwrap().remove(id).unwrap();
            }
            if let Some(id) = case.value.get("changedBind").and_then(Value::as_str) {
                assert!(saved["binds"][id].is_string());
                saved["binds"][id] = json!("different evidence");
            }
            std::fs::write(path, saved.to_string()).unwrap();
        }
        if let Some(steps) = case.value.get("runSteps") {
            let signals = json!({"base": null, "signals": [], "steps": steps, "notRun": [], "reviewers": [], "size": "full"});
            std::fs::write(dir.join("signals.json"), signals.to_string()).unwrap();
        }
        if let Some(binary) = case.value.get("binary").and_then(Value::as_str) {
            std::fs::write(dir.join("binary.json"), binary).unwrap();
        }
        if let Some(open) = case.value.get("open") {
            std::fs::write(dir.join("state.json"), json!({ "open": open }).to_string()).unwrap();
        }
        let before = std::fs::read(dir.join("step-table.json")).ok();
        let result = table(case.str("table")).check_binding(&dir);
        let after = std::fs::read(dir.join("step-table.json")).ok();
        if result.is_ok() && case.value.get("open").is_some() {
            // A carried run is bound to the reading table, and the log records the move.
            let fresh = root.join(format!("{}-fresh", case.id()));
            std::fs::create_dir_all(&fresh).unwrap();
            table(case.str("table")).bind(&fresh).unwrap();
            if parse(after.as_deref())
                != parse(std::fs::read(fresh.join("step-table.json")).ok().as_deref())
            {
                failures.push(format!(
                    "{}: the run was not bound to the new table",
                    case.at()
                ));
            }
            let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap_or_default();
            let line: Value = serde_json::from_str(log.trim()).unwrap_or_default();
            if line["event"] != "step-table-carried"
                || parse(before.as_deref()) != Some(line["from"].clone())
            {
                failures.push(format!("{}: log {log:?}", case.at()));
            }
        } else if before != after {
            failures.push(format!("{}: step-table.json changed", case.at()));
        }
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
        if let (Err(refusal), Some(next)) =
            (&result, case.value.get("next").and_then(Value::as_str))
        {
            let this = std::env::current_exe().unwrap().canonicalize().unwrap();
            let next = next
                .replace("<build>", adlc_packs::binary_version())
                .replace("<binary>", &this.display().to_string());
            if refusal.next != next {
                failures.push(format!("{}: next {:?}", case.at(), refusal.next));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn parse(bytes: Option<&[u8]>) -> Option<Value> {
    serde_json::from_slice(bytes?).ok()
}
