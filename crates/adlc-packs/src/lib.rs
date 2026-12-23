//! Language packs and core-driven build checks.

pub mod base_failures;
pub mod base_packs;
pub mod base_proof;
pub mod changes;
mod check_files;
pub mod check_tool;
pub mod command;
pub mod config;
pub mod external;
pub mod failed_tests;
pub mod learned_lint;
pub mod manifest;
pub mod measure_check;
pub mod measure_findings;
pub mod measure_judgment;
pub mod measure_run;
pub mod measure_summary;
pub mod measure_verdict;
mod module_paths;
mod pack_files;
pub mod practice_plan;
pub mod practice_rules;
mod pytest_outcome;
pub mod reconcile;
mod related_build;
pub mod related_cargo;
mod related_data;
pub mod related_plan;
pub mod related_preflight;
pub mod related_reach;
pub mod related_results;
pub mod related_runners;
pub mod related_selection;
pub mod rule_packs;
pub mod scope_derive;
pub mod static_base;
pub mod static_commands;
pub mod static_overlap;
pub mod steps;
pub mod team_lint;
pub mod team_rules;
pub mod test_data;
pub mod test_failure;
mod test_imports;
pub mod test_modules;
mod test_proof;
pub mod test_record;
pub mod test_results;
mod test_runner;
pub mod test_targets;
pub mod trace;
pub mod visual_capture;
pub mod visual_check;
pub mod whole_skip;

/// The identity of this build, for cache keys: the crate version plus the
/// build commit that a release build bakes in (`ADLC_BUILD_COMMIT`). Without a
/// commit it is the crate version plus a fingerprint of the running binary. It never
/// is the crate version alone, so a branch build or a local build does not
/// share a cache with a release.
pub fn binary_version() -> &'static str {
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

/// A cheap fingerprint of the running binary: its size, its modification time
/// and its first and last megabyte. Hashing every byte of a large debug binary
/// takes seconds, and this runs before the first mutation step of each process.
/// Two builds of different code differ in size, time or code near the ends.
fn hash_of_running_binary() -> String {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    const SAMPLE: u64 = 1 << 20;
    let mut hash = Sha256::new();
    let sampled = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::open(std::env::current_exe()?)?;
        let meta = file.metadata()?;
        hash.update(meta.len().to_le_bytes());
        if let Ok(time) = meta.modified()
            && let Ok(since) = time.duration_since(std::time::UNIX_EPOCH)
        {
            hash.update(since.as_nanos().to_le_bytes());
        }
        let mut buf = Vec::new();
        file.by_ref().take(SAMPLE).read_to_end(&mut buf)?;
        hash.update(&buf);
        buf.clear();
        file.seek(SeekFrom::Start(meta.len().saturating_sub(SAMPLE)))?;
        file.read_to_end(&mut buf)?;
        hash.update(&buf);
        Ok(())
    })();
    if let Err(error) = sampled {
        // An unreadable binary still gets a value that no readable build shares.
        hash.update(format!("unreadable:{error}"));
    }
    adlc_evidence::lower_hex(&hash.finalize())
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

/// The tests in failing test output that libtest flagged as running for over 60
/// seconds and that then failed. A failing run with any is not proof (§6).
pub fn timed_out_tests(output: &str) -> Vec<String> {
    setup::timed_out_tests(output)
}

/// The `test-first` refusal for failing test output with timed-out tests, or `None` when
/// the output is proof. `run_tests` are the function names in the run's changed test files.
pub fn test_first_timeout_refusal(output: &str, run_tests: &[String]) -> Option<PackError> {
    let run = setup::RunTests::from_names(run_tests.iter().cloned());
    setup::timeout_refusal(output, "The test command", Some(&run))
}

/// The `test-first` refusal for failing test output in which no run test failed, or `None`
/// when the output is proof. `run_tests` are the function names in the run's changed test
/// files, and `modules` the names of its standalone test modules.
pub fn test_first_outside_run_refusal(
    output: &str,
    run_tests: &[String],
    modules: &[String],
) -> Option<PackError> {
    let run = setup::RunTests::from_names(run_tests.iter().cloned());
    setup::outside_run_refusal(output, "The test command", &run, |name| {
        modules
            .iter()
            .any(|module| name.starts_with(&format!("{module}::")))
    })
}

/// The `test-first` refusal for a failed pytest run, or `None` when the output is proof
/// (contract §6, "`test-first`: pytest outcomes"). `exit` is the exit code of the test
/// command, and `run_files` are the run's changed test files.
pub fn test_first_pytest_refusal(
    output: &str,
    exit: i32,
    run_files: &[String],
) -> Option<PackError> {
    pytest_outcome::refusal(output, exit, "The test command", run_files)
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

    /// A refusal of a config, for readers of the run base outside this crate.
    pub fn config(message: impl Into<String>, next: impl Into<String>) -> Self {
        Self::new(message, next)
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
pub use setup::{nested_package_folders, take_bin_notices, tool_file};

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
#[cfg(all(test, unix))]
#[path = "../tests/support/mutation_script_unit.rs"]
mod mutation_script_unit;
#[cfg(test)]
#[path = "../tests/support/mutation_step_packs.rs"]
mod mutation_step_tests;
#[cfg(test)]
#[path = "../tests/support/snapshot_reads.rs"]
mod snapshot_read_tests;
#[cfg(test)]
#[path = "../tests/support/test_runner_unit.rs"]
mod test_runner_unit;

/// Commits `.adlc/config.json`, also its removal. The run's checks read the config from
/// commits, never from the working tree (contract §6, "The run's config").
#[cfg(test)]
pub(crate) fn commit_config_for_tests(top: &std::path::Path) {
    let git = |args: &[&str]| adlc_conformance::test_env::git_in(top, args);
    git(&["add", "-A", "--", ".adlc/config.json"]).unwrap();
    // `diff --quiet` fails when the index holds a change.
    if git(&["diff", "--cached", "--quiet"]).is_ok() {
        return;
    }
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "Config",
    ])
    .unwrap();
}
