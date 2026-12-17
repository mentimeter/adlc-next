//! The test command of the mutants, and the record of why it is `test.command` when the
//! change has `test.scopes` that mutation cannot use (contract §11, "Scoped test commands").
//! The record keeps the whole-suite run visible in the result and the summary.
use crate::PackError;
use crate::config::SelectedTest;
use serde_json::{Value, json};

/// The command that runs every mutant, and the fallback record: `null` when the selection
/// gives one command, else why `test.command` runs. `full` reads `test.command`.
pub(crate) fn choose(
    selected: SelectedTest,
    full: impl FnOnce() -> Result<String, PackError>,
) -> Result<(String, Value), PackError> {
    let commands = selected.commands();
    if commands.len() > 1 {
        let commands = commands.into_iter().map(str::to_owned).collect::<Vec<_>>();
        return Ok((
            full()?,
            json!({"reason":"several-scopes","commands":commands}),
        ));
    }
    // A derived related-test command lists files, not a scope. Mutation runs test.command
    // instead and applies its own per-file related runner, so this is no fallback.
    if selected.derived && crate::scope_derive::is_affected_command(&selected.command) {
        return Ok((full()?, Value::Null));
    }
    let fallback = if selected.uncovered.is_empty() {
        Value::Null
    } else {
        json!({"reason":"uncovered","files":selected.uncovered})
    };
    Ok((selected.command, fallback))
}

/// The line that says why every mutant runs `test.command`. Empty without a fallback.
pub(crate) fn summary(result: &Value) -> String {
    let fallback = &result["testCommandFallback"];
    let why = match fallback["reason"].as_str() {
        Some("several-scopes") => format!(
            "the change needs several test.scopes commands ({})",
            names(&fallback["commands"])
        ),
        Some("uncovered") => format!("no test.scopes entry covers {}", names(&fallback["files"])),
        _ => return String::new(),
    };
    format!(
        "\ntest command fallback: every mutant runs test.command (`{}`), the whole suite, because {why}. Keep a change inside one test.scopes entry so that mutation runs that entry's command.",
        result["testCommand"].as_str().unwrap_or_default()
    )
}

/// Prints the fallback before any mutant runs, so a long whole-suite run is never silent.
pub(crate) fn notice(command: &str, fallback: &Value) {
    let line = summary(&json!({"testCommand":command,"testCommandFallback":fallback}));
    if !line.is_empty() {
        eprintln!("{}", line.trim_start());
    }
}

fn names(list: &Value) -> String {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}
