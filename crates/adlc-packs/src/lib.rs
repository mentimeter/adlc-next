//! Language packs and core-driven build checks.

pub mod base_proof;
pub mod changes;
mod check_files;
pub mod command;
pub mod config;
pub mod freeze;
pub mod manifest;
pub mod review_rerun;
pub mod rule_packs;
pub mod static_commands;
pub mod steps;
pub mod test_modules;
pub mod test_results;
pub mod test_targets;
pub mod trace;

pub(crate) const BINARY_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A test prints this at the start of a line when its own fixture did not run.
/// A failing test run with such a line is not proof of missing behaviour (§6).
pub const FIXTURE_NOT_RUN: &str = "ADLC-FIXTURE-NOT-RUN:";

/// The first line of failing test output that starts with [`FIXTURE_NOT_RUN`],
/// after leading whitespace, cut to 400 characters.
pub fn fixture_not_run_line(output: &str) -> Option<String> {
    setup::fixture_line(output)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackError {
    pub message: String,
    pub next: String,
    pub cause: Option<&'static str>,
    pub(crate) kind: ErrorKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorKind {
    Other,
    ProgramUnavailable,
    Setup,
    Progressed,
    Refusal(&'static str),
}

impl PackError {
    pub fn code(&self) -> &'static str {
        match self.kind {
            ErrorKind::Refusal(code) => code,
            ErrorKind::Setup => "setup",
            _ => "not-ready",
        }
    }
    pub(crate) fn new(message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            next: next.into(),
            cause: None,
            kind: ErrorKind::Other,
        }
    }

    pub fn with_cause(mut self, cause: &'static str) -> Self {
        self.cause = Some(cause);
        self
    }
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.message, self.next)
    }
}

impl std::error::Error for PackError {}
pub mod mutation;
mod setup;

#[cfg(all(test, unix))]
#[path = "../tests/support/hostile_config_unit.rs"]
mod hostile_config_unit;
pub mod lint;
#[cfg(test)]
#[path = "../tests/support/mutation_carry_unit.rs"]
mod mutation_carry_unit;
#[cfg(all(test, unix))]
#[path = "../tests/support/mutation_related_unit.rs"]
mod mutation_related_unit;
#[cfg(all(test, windows))]
#[path = "../tests/support/mutation_related_windows.rs"]
mod mutation_related_windows;
#[cfg(test)]
#[path = "../tests/support/mutation_step_packs.rs"]
mod mutation_step_tests;
#[cfg(test)]
#[path = "../tests/support/snapshot_reads.rs"]
mod snapshot_read_tests;
