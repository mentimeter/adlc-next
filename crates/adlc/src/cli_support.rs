//! Step-table selection and the verb names that ADLC shares with the binary.
use crate::{engine::Engine, refusal::Refusal, steps};
use std::ffi::OsStr;

/// Every command name and alias of the verb table, hidden verbs included.
pub fn cli_verbs() -> &'static [&'static str] {
    &[
        "start",
        "next",
        "done",
        "answer",
        "status",
        "rebase",
        "move",
        "restack",
        "dashboard",
        "dash",
        "runs",
        "why",
        "serve",
        "hook",
        "mcp",
        "approve",
        "grant",
        "stop",
        "resume",
        "archive",
        "delegate",
        "countersign",
        "report",
        "artifacts",
        "feedback",
        "reopen",
        "repin",
        "learn",
        "stats",
        "verify",
        "conformance",
        "review-eval",
        "measure",
        "doctor",
        "setup",
        "disable",
        "uninstall",
        "init",
        "settings",
        "update",
        "completion",
        "__open-runs",
        "__auto-update",
        "__forward",
        "__complete",
    ]
}

/// Whether `word` names a command or alias of the verb table.
pub fn is_cli_verb(word: &str) -> bool {
    cli_verbs().contains(&word)
}

/// Whether this build accepts the fixture step tables.
pub fn fixture_tables_enabled() -> bool {
    cfg!(feature = "fixture-tables")
}

/// The step table that `ADLC_NEXT_STEP_TABLE` names, or `builtin` when it is unset.
pub fn select_table(name: Option<&OsStr>, fixtures: bool) -> Result<steps::StepTable, String> {
    let table = match name {
        None => steps::builtin(),
        Some(value) if value == "builtin" => steps::builtin(),
        Some(value)
            if value.to_str().is_some_and(steps::is_fixture_table)
                && (!fixtures || !cfg!(feature = "fixture-tables")) =>
        {
            return Err(format!(
                "The `{}` step table is test-only. To continue, unset ADLC_NEXT_STEP_TABLE or use builtin.",
                value.to_string_lossy()
            ));
        }
        #[cfg(feature = "fixture-tables")]
        Some(value) if value == "planning" => steps::planning(),
        #[cfg(feature = "fixture-tables")]
        Some(value) if value == "signals-fixture" => steps::signals_fixture(),
        #[cfg(feature = "fixture-tables")]
        Some(value) if value == "stubs" => steps::stubs(),
        #[cfg(feature = "fixture-tables")]
        Some(value) if value == "build-steps" => steps::build_steps(),
        Some(_) => {
            return Err(if fixtures && cfg!(feature = "fixture-tables") {
                "Unknown ADLC_NEXT_STEP_TABLE. Use builtin, planning, signals-fixture, stubs or build-steps, or unset it.".into()
            } else {
                "Unknown ADLC_NEXT_STEP_TABLE. Use builtin or unset it.".into()
            });
        }
    };
    Ok(table)
}

/// A new engine with this process's step table and the personal settings.
pub fn engine_at(cwd: std::path::PathBuf) -> Result<Engine, String> {
    let name = std::env::var_os("ADLC_NEXT_STEP_TABLE");
    let table = select_table(name.as_deref(), fixture_tables_enabled())?;
    Ok(Engine::new(cwd, table)
        .with_repo_list(crate::dashboard::repos::configured_path())
        .with_settings(crate::settings::personal_file()))
}

/// The engine for a confirmed action in another worktree, with this process's step table.
pub fn engine_for(cwd: std::path::PathBuf) -> Result<Engine, Refusal> {
    engine_at(cwd).map_err(|message| {
        Refusal::new(
            "config",
            format!("Cannot load the step table: {message}"),
            "Fix ADLC_NEXT_STEP_TABLE, then request the confirmation again.",
        )
    })
}

/// This process's step table, for a run operation outside the engine, such as a move.
pub fn step_table() -> Result<steps::StepTable, Refusal> {
    let name = std::env::var_os("ADLC_NEXT_STEP_TABLE");
    select_table(name.as_deref(), fixture_tables_enabled()).map_err(|message| {
        Refusal::new(
            "config",
            format!("Cannot load the step table: {message}"),
            "Fix ADLC_NEXT_STEP_TABLE, then try again.",
        )
    })
}
