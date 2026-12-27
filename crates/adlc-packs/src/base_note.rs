//! The note of a failed base run at `base-proof` (contract §6, "`base-proof`: a failed base
//! run goes on").
//!
//! When the red-base rule gives no proof, `base-proof` saves what failed. ADLC opens the next
//! step, and `build` repairs the failure. ADLC then runs the base proof once more and either
//! records the proof or flags the failure. The note holds the failed command, its exit, its log
//! and each failed test that the pack names.
use serde_json::{Value, json};
use std::path::Path;

/// The run-folder file of the note.
pub const FILE: &str = "base-proof-note.json";
const SCHEMA: &str = "adlc.base-proof-note/1";

/// The refusal causes of a base run that gave no proof and that the note covers.
pub const CAUSES: [&str; 5] = [
    "base-proof-base-red",
    "base-proof-command-failed",
    "base-proof-no-test-ran",
    "base-proof-timeout",
    "base-proof-signal",
];

/// Whether `cause` is a cause that the note covers.
pub fn covers(cause: &str) -> bool {
    CAUSES.contains(&cause)
}

/// What a failed base run leaves in the note.
pub struct Failure<'a> {
    pub cause: &'a str,
    pub command: &'a str,
    pub exit: &'a str,
    /// The log of the failed command, from the repository root.
    pub log: &'a str,
    /// The failed tests that the pack names.
    pub tests: &'a [String],
}

/// Saves the note of a failed base run. The note starts unaccepted: ADLC accepts it when it
/// opens the next step with the note as repair work. A failed write keeps no note.
pub fn save(run_dir: &Path, failure: &Failure<'_>) {
    let record = json!({
        "schema": SCHEMA,
        "cause": failure.cause,
        "command": failure.command,
        "exit": failure.exit,
        "log": failure.log,
        "tests": failure.tests,
        "accepted": false,
    });
    let path = run_dir.join(FILE);
    if adlc_evidence::write_atomic(&path, format!("{record}\n").as_bytes()).is_err() {
        let _ = std::fs::remove_file(&path);
    }
}

/// The saved note, when it is readable and of this schema.
pub fn current(run_dir: &Path) -> Option<Value> {
    let path = run_dir.join(FILE);
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return None;
    }
    let record: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (record["schema"] == SCHEMA && record["cause"].is_string()).then_some(record)
}

/// The note that ADLC accepted as repair work for `build`.
pub fn accepted(run_dir: &Path) -> Option<Value> {
    current(run_dir).filter(|record| record["accepted"] == true)
}

/// Accepts the saved note. Returns whether a note was there to accept.
pub fn accept(run_dir: &Path) -> bool {
    let Some(mut record) = current(run_dir) else {
        return false;
    };
    record["accepted"] = json!(true);
    adlc_evidence::write_atomic(&run_dir.join(FILE), format!("{record}\n").as_bytes()).is_ok()
}

/// Removes the note. A missing note is no error.
pub fn clear(run_dir: &Path) {
    let _ = std::fs::remove_file(run_dir.join(FILE));
}

/// The failed tests that `record` names.
pub fn tests(record: &Value) -> Vec<String> {
    record["tests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The text that the `build` packet adds for an accepted note: the failed command and each
/// failed test, and the repair work.
pub fn build_sentence(run_dir: &Path) -> Option<String> {
    let record = accepted(run_dir)?;
    let command = record["command"].as_str().unwrap_or_default();
    let exit = record["exit"].as_str().unwrap_or("a failure");
    let mut text = format!(
        "The base run of `base-proof` failed with {exit} and gave no proof. ADLC noted it and went on. The command was `{}`.",
        command.replace('`', "'")
    );
    let tests = tests(&record);
    if tests.is_empty() {
        text.push_str(
            " The pack named no failed test. Repair the local, untracked setup in the repository that the command needs, such as a folder that it reads. If the command needs a tool that the machine lacks, call done with `reason` that names it.",
        );
    } else {
        let shown: Vec<String> = tests
            .iter()
            .take(10)
            .map(|name| format!("`{name}`"))
            .collect();
        text.push_str(&format!(
            " Failed tests: {}. Make each of these tests that fails at HEAD pass, and repair the local, untracked setup in the repository that the command needs.",
            shown.join(", ")
        ));
    }
    if let Some(log) = record["log"].as_str().filter(|log| !log.is_empty()) {
        text.push_str(&format!(" Its log is `{log}`."));
    }
    text.push_str(
        " When the checks of `build` pass, ADLC runs the base proof once more. If that gives no proof, ADLC flags the failure and goes on.",
    );
    Some(text)
}
