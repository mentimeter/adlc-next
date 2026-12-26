//! The record of test commands that timed out, and the rules that stop the core from
//! starting a test command again on the same tree or with too little time left
//! (contract §6, "A test command that timed out on this tree").
use crate::{PackError, command::running, config};
use serde_json::{Map, Value, json};
use std::{path::Path, time::Duration};

/// The record in the run folder of test commands that stopped at their time limit.
pub const TIMED_OUT_FILE: &str = "timed-out-commands.json";
const TIMED_OUT_SCHEMA: &str = "adlc.timed-out-commands/1";
/// The record in the run folder of test commands that the step left to CI.
pub const LEFT_TO_CI_FILE: &str = "left-to-ci.json";
const LEFT_TO_CI_SCHEMA: &str = "adlc.left-to-ci-run/1";
/// The schema of the `left-to-ci` statement evidence.
pub const LEFT_TO_CI_EVIDENCE_SCHEMA: &str = "adlc.left-to-ci/1";
/// The refusal cause when the core does not start a test command again: it timed out on
/// this tree, or its recorded time does not fit the time left.
pub const NOT_STARTED_CAUSE: &str = "test-command-not-started";
/// The most commands that each record keeps.
const LIMIT: usize = 100;

/// What the core does before a test command starts.
#[derive(Debug)]
pub enum Guard {
    /// Run the command as usual.
    Run,
    /// The command is left to CI, recorded for the step's statement. Do not run it.
    LeftToCi,
    /// The step asks the owner at once. Do not run the command and spend no try.
    Ask(PackError),
}

fn subject(top: &Path) -> Option<(String, String)> {
    adlc_evidence::subject(top, "HEAD", None)
        .ok()
        .map(|subject| (subject.git_commit, subject.git_tree))
}

fn read(path: &Path, schema: &str, list: &str) -> Vec<Value> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    if bytes.len() > 512 * 1024 {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    if value["schema"] != schema {
        return Vec::new();
    }
    value[list].as_array().cloned().unwrap_or_default()
}

fn write_list(path: &Path, schema: &str, list: &str, mut entries: Vec<Value>) {
    if entries.len() > LIMIT {
        entries.drain(..entries.len() - LIMIT);
    }
    let record = json!({"schema": schema, list: entries});
    let _ = adlc_evidence::write_atomic(path, format!("{record}\n").as_bytes());
}

fn keep_current(entries: &mut Vec<Value>, commit: &str, tree: &str, command: Option<&str>) {
    entries.retain(|entry| {
        entry["commit"].as_str() == Some(commit)
            && entry["tree"].as_str() == Some(tree)
            && command.is_none_or(|command| entry["command"].as_str() != Some(command))
    });
}

/// Keeps the timeout of `command` at `step` on the current tree and its step budget.
pub fn record_timeout(
    top: &Path,
    run_dir: &Path,
    step: &str,
    command: &str,
    took: Duration,
    budget: Duration,
    available: Duration,
) {
    let Some((commit, tree)) = subject(top) else {
        return;
    };
    let path = run_dir.join(TIMED_OUT_FILE);
    let mut entries = read(&path, TIMED_OUT_SCHEMA, "entries");
    keep_current(&mut entries, &commit, &tree, Some(command));
    entries.push(json!({
        "step": step,
        "commit": commit,
        "tree": tree,
        "command": command,
        "tookMs": u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
        "budgetMs": u64::try_from(budget.as_millis()).unwrap_or(u64::MAX),
        "availableMs": u64::try_from(available.as_millis()).unwrap_or(u64::MAX),
        "at": adlc_base::clock::now_ms(),
    }));
    write_list(&path, TIMED_OUT_SCHEMA, "entries", entries);
}

fn clear_left_to_ci(run_dir: &Path, commit: &str, tree: &str, command: &str) {
    let path = run_dir.join(LEFT_TO_CI_FILE);
    let mut entries = read(&path, LEFT_TO_CI_SCHEMA, "entries");
    let before = entries.len();
    keep_current(&mut entries, commit, tree, Some(command));
    if entries.len() != before {
        write_list(&path, LEFT_TO_CI_SCHEMA, "entries", entries);
    }
}

#[allow(clippy::too_many_arguments)]
fn record_left_to_ci(
    top: &Path,
    run_dir: &Path,
    step: &str,
    command: &str,
    checks: &[String],
    reason: &str,
    recorded_ms: Option<u64>,
    remaining_ms: Option<u64>,
    budget_ms: u64,
) {
    let Some((commit, tree)) = subject(top) else {
        return;
    };
    let path = run_dir.join(LEFT_TO_CI_FILE);
    let mut entries = read(&path, LEFT_TO_CI_SCHEMA, "entries");
    keep_current(&mut entries, &commit, &tree, Some(command));
    entries.push(json!({
        "step": step,
        "commit": commit,
        "tree": tree,
        "command": command,
        "reason": reason,
        "ciChecks": checks,
        "recordedMs": recorded_ms,
        "remainingMs": remaining_ms,
        "budgetMs": budget_ms,
        "at": adlc_base::clock::now_ms(),
    }));
    write_list(&path, LEFT_TO_CI_SCHEMA, "entries", entries);
}

fn ask(command: &str, reason: &str, took_ms: u64, remaining_ms: u64, budget_ms: u64) -> PackError {
    let message = match reason {
        "timeout" => format!(
            "The test command `{command}` ran for {} s on this tree in this run, and the core stopped it at the step time limit ({} s). The core did not start it again on the same tree with the same command and budget.",
            took_ms as f64 / 1000.0,
            budget_ms as f64 / 1000.0
        ),
        _ => format!(
            "The test command `{command}` took {} s the last time it ran in this run, and only {} s of the step budget was left. The core did not start it.",
            took_ms as f64 / 1000.0,
            remaining_ms as f64 / 1000.0
        ),
    };
    crate::trace::cause(NOT_STARTED_CAUSE);
    PackError::new(
        message,
        "Do not change code for this: no test failed. To run the test command again, commit a change, use a larger test.budgetSeconds, or lower the load or narrow the command. Then call done.",
    )
    .with_cause(NOT_STARTED_CAUSE)
}

/// Decides whether `command` starts at `step`. `remaining` is the time left in the step
/// budget, and `leave_to_ci` is false at `test-first`, where a skipped command cannot prove
/// a failing test.
#[allow(clippy::too_many_arguments)]
pub fn before_test_command(
    top: &Path,
    run_dir: &Path,
    step: &str,
    command: &str,
    remaining: Duration,
    budget: Duration,
    leave_to_ci: bool,
) -> Result<Guard, PackError> {
    let Some((commit, tree)) = subject(top) else {
        return Ok(Guard::Run);
    };
    let budget_ms = u64::try_from(budget.as_millis()).unwrap_or(u64::MAX);
    let remaining_ms = u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX);
    let timeout_path = run_dir.join(TIMED_OUT_FILE);
    let mut timeouts = read(&timeout_path, TIMED_OUT_SCHEMA, "entries");
    let mut timeout_hit: Option<(u64, u64)> = None;
    let mut changed = false;
    timeouts.retain(|entry| {
        let same = entry["commit"].as_str() == Some(commit.as_str())
            && entry["tree"].as_str() == Some(tree.as_str())
            && entry["command"].as_str() == Some(command);
        if !same {
            return entry["commit"].as_str() == Some(commit.as_str())
                && entry["tree"].as_str() == Some(tree.as_str());
        }
        let recorded_budget = entry["budgetMs"].as_u64().unwrap_or(0);
        let recorded_available = entry["availableMs"].as_u64().unwrap_or(recorded_budget);
        // A larger step budget or a materially larger time limit clears the record. Small
        // differences from setup overhead on a retry keep the same budget.
        if budget_ms <= recorded_budget && remaining_ms <= recorded_available.saturating_add(1_000)
        {
            timeout_hit = Some((entry["tookMs"].as_u64().unwrap_or(0), recorded_budget));
            true
        } else {
            changed = true;
            false
        }
    });
    if changed {
        write_list(&timeout_path, TIMED_OUT_SCHEMA, "entries", timeouts);
    }
    let mut hit: Option<(&str, u64, u64, u64)> = timeout_hit.map(|(took, recorded_budget)| {
        (
            "timeout",
            took,
            remaining_ms,
            recorded_budget.min(budget_ms),
        )
    });
    if hit.is_none()
        && let Some((ms, _)) = running::earlier(run_dir, command)
        && ms > remaining_ms
    {
        hit = Some(("fit", ms, remaining_ms, budget_ms));
    }
    let Some((reason, recorded_ms, left_ms, hit_budget_ms)) = hit else {
        clear_left_to_ci(run_dir, &commit, &tree, command);
        return Ok(Guard::Run);
    };
    if leave_to_ci && let Some(checks) = config::ci_checks(top, config::At::Run(run_dir))? {
        record_left_to_ci(
            top,
            run_dir,
            step,
            command,
            &checks,
            reason,
            Some(recorded_ms),
            Some(left_ms),
            hit_budget_ms,
        );
        return Ok(Guard::LeftToCi);
    }
    Ok(Guard::Ask(ask(
        command,
        reason,
        recorded_ms,
        left_ms,
        hit_budget_ms,
    )))
}

fn commands_json(entries: &[Value], tree: &str, commit: &str, step: Option<&str>) -> Vec<Value> {
    entries
        .iter()
        .filter(|entry| {
            entry["tree"].as_str() == Some(tree)
                && entry["commit"].as_str() == Some(commit)
                && step.is_none_or(|step| entry["step"].as_str() == Some(step))
        })
        .map(|entry| {
            json!({
                "step": entry["step"],
                "command": entry["command"],
                "reason": entry["reason"],
                "ciChecks": entry["ciChecks"],
                "recordedMs": entry["recordedMs"],
                "remainingMs": entry["remainingMs"],
                "budgetMs": entry["budgetMs"],
            })
        })
        .collect()
}

/// The `left-to-ci` evidence value of `step` on `commit` and `tree`, or `None` when the
/// step left no test command to CI.
pub fn statement_left_to_ci(
    run_dir: &Path,
    step: &str,
    tree: &str,
    commit: &str,
) -> Result<Option<Value>, PackError> {
    let entries = read(&run_dir.join(LEFT_TO_CI_FILE), LEFT_TO_CI_SCHEMA, "entries");
    let commands = commands_json(&entries, tree, commit, Some(step));
    if commands.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({
        "schema": LEFT_TO_CI_EVIDENCE_SCHEMA,
        "tree": tree,
        "commands": commands,
    })))
}

/// The `left-to-ci` evidence value for a closing statement: every step's commands on the
/// tree, or `None` when no step left a test command to CI.
pub fn statement_left_to_ci_all(
    run_dir: &Path,
    tree: &str,
    commit: &str,
) -> Result<Option<Value>, PackError> {
    let entries = read(&run_dir.join(LEFT_TO_CI_FILE), LEFT_TO_CI_SCHEMA, "entries");
    let commands = commands_json(&entries, tree, commit, None);
    if commands.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({
        "schema": LEFT_TO_CI_EVIDENCE_SCHEMA,
        "tree": tree,
        "commands": commands,
    })))
}

/// A record from a statement's `left-to-ci` evidence, for the core to show in a notice,
/// the pull request and the gate.
pub fn left_to_ci_commands(record: &Value) -> Result<Vec<Map<String, Value>>, PackError> {
    if record["schema"] != LEFT_TO_CI_EVIDENCE_SCHEMA || !record["tree"].is_string() {
        return Err(PackError::new(
            "The left-to-ci evidence has an unknown schema or tree.",
            "Restore the run's original evidence ref, then retry.",
        ));
    }
    let Some(commands) = record["commands"].as_array() else {
        return Err(PackError::new(
            "The left-to-ci evidence has no command list.",
            "Restore the run's original evidence ref, then retry.",
        ));
    };
    let mut out = Vec::new();
    for command in commands {
        let Some(object) = command.as_object() else {
            return Err(PackError::new(
                "The left-to-ci evidence holds a command that is not an object.",
                "Restore the run's original evidence ref, then retry.",
            ));
        };
        if object
            .get("command")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
            || object
                .get("step")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            || !matches!(
                object.get("reason").and_then(Value::as_str),
                Some("timeout" | "fit")
            )
            || !object
                .get("ciChecks")
                .and_then(Value::as_array)
                .is_some_and(|checks| {
                    !checks.is_empty() && checks.iter().all(|check| check.as_str().is_some())
                })
        {
            return Err(PackError::new(
                "A left-to-ci command has an invalid field.",
                "Restore the run's original evidence ref, then retry.",
            ));
        }
        out.push(object.clone());
    }
    Ok(out)
}

/// The warning line of one command left to CI for a step reply or the pull request.
pub fn left_to_ci_line(command: &Map<String, Value>) -> String {
    let name = command.get("command").and_then(Value::as_str).unwrap_or("");
    let step = command.get("step").and_then(Value::as_str).unwrap_or("");
    let checks: Vec<String> = command
        .get("ciChecks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|check| format!("`{check}`"))
        .collect();
    let reason = match command.get("reason").and_then(Value::as_str) {
        Some("timeout") => {
            let took = command
                .get("recordedMs")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let budget = command.get("budgetMs").and_then(Value::as_u64).unwrap_or(0);
            format!(
                "it timed out on this tree earlier in this run after {} s with a {} s budget",
                took as f64 / 1000.0,
                budget as f64 / 1000.0
            )
        }
        _ => {
            let took = command
                .get("recordedMs")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let left = command
                .get("remainingMs")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            format!(
                "its last run in this run took {} s and only {} s of the step budget was left",
                took as f64 / 1000.0,
                left as f64 / 1000.0
            )
        }
    };
    format!(
        "Warning: step `{step}` left the test command `{name}` to CI ({}): {reason}.",
        checks.join(", ")
    )
}
