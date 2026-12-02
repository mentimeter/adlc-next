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
pub mod test_targets;
pub mod trace;

/// The identity of this build, for cache keys: the crate version plus the
/// build commit that a release build bakes in (`ADLC_BUILD_COMMIT`). Without a
/// commit it is the crate version plus a hash of the running binary. It never
/// is the crate version alone, so a branch build or a local build does not
/// share a cache with a release.
pub(crate) fn binary_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| build_identity(option_env!("ADLC_BUILD_COMMIT"), hash_of_running_binary))
}

fn build_identity(commit: Option<&str>, binary_hash: impl FnOnce() -> String) -> String {
    let version = env!("CARGO_PKG_VERSION");
    match commit.map(str::trim).filter(|commit| !commit.is_empty()) {
        Some(commit) => format!("{version}+commit.{commit}"),
        None => format!("{version}+binary.{}", binary_hash()),
    }
}

fn hash_of_running_binary() -> String {
    use sha2::{Digest, Sha256};
    let bytes = std::env::current_exe().and_then(std::fs::read);
    // An unreadable binary still gets a value that no readable build shares.
    let digest = Sha256::digest(bytes.unwrap_or_else(|e| format!("unreadable:{e}").into_bytes()));
    adlc_evidence::lower_hex(&digest)
}

#[cfg(test)]
mod build_identity_tests {
    use super::build_identity;

    #[test]
    fn a_baked_commit_joins_the_version() {
        let id = build_identity(Some("abc123"), || unreachable!());
        assert_eq!(id, format!("{}+commit.abc123", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn no_commit_falls_back_to_the_binary_hash_and_never_to_the_version_alone() {
        for none in [None, Some(""), Some("  ")] {
            let id = build_identity(none, || "h1".into());
            assert_eq!(id, format!("{}+binary.h1", env!("CARGO_PKG_VERSION")));
            assert_ne!(id, env!("CARGO_PKG_VERSION"));
        }
        assert_ne!(
            build_identity(None, || "h1".into()),
            build_identity(None, || "h2".into())
        );
    }

    #[test]
    fn this_build_is_not_the_bare_crate_version() {
        assert_ne!(super::binary_version(), env!("CARGO_PKG_VERSION"));
        assert!(super::binary_version().starts_with(env!("CARGO_PKG_VERSION")));
    }
}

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
