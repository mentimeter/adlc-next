//! The head failures of a retroactive run (contract §6, "`base-proof`: a red head").
//!
//! When the commits' own tests fail at their recorded head and the pack names each failed
//! test, `base-proof` records them here and the run goes on. `build` must make each head
//! failure pass, and the run record lists the repairs with the commit that made them.
use serde_json::{Value, json};
use std::path::Path;

/// The run-folder file of the record.
pub const FILE: &str = "head-failures.json";
const SCHEMA: &str = "adlc.head-failures/1";

/// Saves one failed test command at `head`. Each save replaces the last record. A failed
/// write keeps no record, so no old one stays.
pub fn save(
    run_dir: &Path,
    head: &str,
    command: &str,
    exit: &str,
    tests: &[String],
    output: &str,
    log: &str,
) {
    if tests.is_empty() {
        return;
    }
    let record = json!({
        "schema": SCHEMA,
        "head": head,
        "commands": [{
            "command": command,
            "exit": exit,
            "tests": tests,
            "tail": crate::failed_tests::tail(output),
            "log": log,
        }],
    });
    let path = run_dir.join(FILE);
    if adlc_evidence::write_atomic(&path, format!("{record}\n").as_bytes()).is_err() {
        let _ = std::fs::remove_file(&path);
    }
}

/// The saved record, when it is readable and of this schema.
pub fn last(run_dir: &Path) -> Option<Value> {
    let path = run_dir.join(FILE);
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return None;
    }
    let record: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (record["schema"] == SCHEMA && record["commands"].is_array()).then_some(record)
}

/// The failed tests that the saved record names, each once, in command order.
pub fn names(record: &Value) -> Vec<String> {
    let mut names = Vec::new();
    for name in record["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|command| command["tests"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
    {
        if !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    names
}

/// The failed tests that the record in `run_dir` names. Empty without a readable record.
pub fn names_in(run_dir: &Path) -> Vec<String> {
    last(run_dir)
        .map(|record| names(&record))
        .unwrap_or_default()
}

/// The head failure the record in `run_dir` names, as `(head, names, log)`.
pub fn summary(run_dir: &Path) -> Option<(String, Vec<String>, String)> {
    let record = last(run_dir)?;
    let head = record["head"].as_str().unwrap_or_default().to_owned();
    let names = names(&record);
    if names.is_empty() {
        return None;
    }
    let log = record["commands"][0]["log"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    Some((head, names, log))
}

/// One run-record entry for each failed test of the record in `run_dir`, repaired at
/// `commit`.
pub fn repaired_entries(run_dir: &Path, commit: &str) -> Vec<Value> {
    let Some(record) = last(run_dir) else {
        return Vec::new();
    };
    let head = record["head"].as_str().unwrap_or_default();
    let mut entries = Vec::new();
    for command in record["commands"].as_array().into_iter().flatten() {
        let name = command["command"].as_str().unwrap_or_default();
        let log = command["log"].as_str().unwrap_or_default();
        for test in command["tests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            entries.push(json!({
                "head": head,
                "commit": commit,
                "command": name,
                "test": test,
                "log": log,
            }));
        }
    }
    entries
}

/// Removes the head-failure record when the run has repaired it.
pub fn clear(run_dir: &Path) -> Result<(), crate::PackError> {
    match std::fs::remove_file(run_dir.join(FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(crate::PackError::new(
            format!("Cannot remove the old {FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}
