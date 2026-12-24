//! The run's `step-table.json` binding, checked against the conformance vectors.

use adlc_conformance::{schema, vectors};
use adlc_core::steps::{self, StepTable};
use serde_json::{Value, json};
use sha2::Digest;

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
        // The run folder is named by the run id, as the core expects.
        let dir = root.join(case.id()).join(RUN);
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
        // The build that started the run. A kept copy of it has its hash as the name.
        let started = b"the build that started the run";
        let started_hash = adlc_evidence::lower_hex(&sha2::Sha256::digest(started));
        if let Some(binary) = case.value.get("binary").and_then(Value::as_str) {
            let binary = binary
                .replace("<sha256>", &started_hash)
                .replace("<build>", adlc_packs::binary_version());
            std::fs::write(dir.join("binary.json"), binary).unwrap();
        }
        let kept = case.value.get("kept").map(|_| {
            let folder = root.join(case.id()).join("kept-builds");
            std::fs::create_dir_all(&folder).unwrap();
            set_mode(&folder, 0o700);
            // Same name, other bytes: a copy that is not the build that started the run.
            let copy = folder.join(&started_hash);
            std::fs::write(&copy, b"another program").unwrap();
            set_mode(&copy, 0o500);
            folder
        });
        if let Some(open) = case.value.get("open") {
            // An open step waits for the owner with one open question, so a move that went back
            // shows that it asks the owner nothing.
            let signals = std::fs::read(dir.join("signals.json"))
                .ok()
                .map(|bytes| adlc_evidence::lower_hex(&sha2::Sha256::digest(bytes)));
            let state = json!({
                "run": RUN,
                "request": "change the greeting",
                "session": "s-1",
                "open": open,
                "status": case.value.get("status").unwrap_or(&json!("open")),
                "flail": {"stub-one": 1, "build": 2},
                "rounds": {"build:failed": 1},
                "waiting_for": "owner",
                "questions": [{"id": "handover-stub-one", "text": "Retry?", "options": ["retry"]}],
                "answers": [],
                "signals_sha256": signals,
            });
            std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
        }
        let files_before = files(&dir);
        let before = std::fs::read(dir.join("step-table.json")).ok();
        // The preview that `adlc-next update` reads changes nothing and says what the check does.
        let preview = table(case.str("table")).preview(&dir);
        if files(&dir) != files_before {
            failures.push(format!("{}: the preview changed the run", case.at()));
        }
        let expected = match case.str("expect") {
            "accept" => None,
            "step-table-went-back" => Some(steps::Preview::Back(case.str("stepAfter").into())),
            _ => Some(steps::Preview::Refuse),
        };
        let matches = match &expected {
            None => matches!(preview, steps::Preview::Same | steps::Preview::Carry),
            Some(expected) => preview == *expected,
        };
        if !matches {
            failures.push(format!("{}: preview {preview:?}", case.at()));
        }
        let result = table(case.str("table")).check_binding_in(&dir, kept.as_deref());
        let after = std::fs::read(dir.join("step-table.json")).ok();
        if case.str("expect") == "step-table-went-back" {
            went_back(case, &dir, &files_before, before.as_deref(), &mut failures);
        } else if result.is_ok() && case.value.get("open").is_some() {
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
        if let (Err(refusal), Some(relay)) = (&result, case.value.get("relay")) {
            let reply = refusal.to_json();
            if reply["refusal"]["relay"] != *relay {
                failures.push(format!(
                    "{}: relay {}",
                    case.at(),
                    reply["refusal"]["relay"]
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[cfg(unix)]
fn set_mode(path: &std::path::Path, bits: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap();
}

#[cfg(not(unix))]
fn set_mode(_path: &std::path::Path, _bits: u32) {}

/// The run id of every case.
const RUN: &str = "T-0000000000000000000000000A";

/// Each file in `dir`, with its bytes.
fn files(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, std::fs::read(entry.path()).unwrap_or_default())
        })
        .collect()
}

/// A run that went back: it is bound to the reading table, the log records the move, the
/// changed step is open with no owner question, and only the run's own files changed.
fn went_back(
    case: &vectors::Case,
    dir: &std::path::Path,
    files_before: &std::collections::BTreeMap<String, Vec<u8>>,
    before: Option<&[u8]>,
    failures: &mut Vec<String>,
) {
    let fresh = dir.with_file_name(format!("{RUN}-fresh"));
    std::fs::create_dir_all(&fresh).unwrap();
    table(case.str("table")).bind(&fresh).unwrap();
    let read =
        |dir: &std::path::Path, name: &str| parse(std::fs::read(dir.join(name)).ok().as_deref());
    if read(dir, "step-table.json") != read(&fresh, "step-table.json") {
        failures.push(format!(
            "{}: the run was not bound to the new table",
            case.at()
        ));
    }
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap_or_default();
    let line: Value = serde_json::from_str(log.trim()).unwrap_or_default();
    if line["event"] != "step-table-went-back"
        || parse(before) != Some(line["from"].clone())
        || line["to"] != read(&fresh, "step-table.json").unwrap_or_default()
        || line["step"] != case.value["stepAfter"]
        || !line["ts"].is_u64()
    {
        failures.push(format!("{}: log {log:?}", case.at()));
    }
    let state = read(dir, "state.json").unwrap_or_default();
    let changed = case.value["stepAfter"].as_str().unwrap_or_default();
    if state["open"] != case.value["openAfter"]
        || state["waiting_for"] != "agent"
        || state.get("questions") != Some(&json!([]))
        || state["flail"].get(changed).is_some()
        || state
            .get("rounds")
            .is_some_and(|rounds| rounds.get(format!("{changed}:failed")).is_some())
        || state["answers"] != json!([])
    {
        failures.push(format!("{}: state {state}", case.at()));
    }
    if let Some(steps) = case.value.get("runStepsAfter") {
        let bytes = std::fs::read(dir.join("signals.json")).unwrap_or_default();
        let signals = parse(Some(&bytes)).unwrap_or_default();
        if signals["steps"] != *steps
            || state["signals_sha256"]
                != json!(adlc_evidence::lower_hex(&sha2::Sha256::digest(&bytes)))
        {
            failures.push(format!("{}: signals {signals}", case.at()));
        }
    }
    // The move writes only run files. It has no repository, so the run's commits stay.
    let moved = [
        "state.json",
        "signals.json",
        "step-table.json",
        "log.jsonl",
        "binary.json",
    ];
    let locks = ["state.lock", "step-table.lock"];
    let after = files(dir);
    for name in files_before.keys().chain(after.keys()) {
        if files_before.get(name) != after.get(name)
            && !moved.contains(&name.as_str())
            && !locks.contains(&name.as_str())
        {
            failures.push(format!("{}: the move changed {name}", case.at()));
        }
    }
}

fn parse(bytes: Option<&[u8]>) -> Option<Value> {
    serde_json::from_slice(bytes?).ok()
}
