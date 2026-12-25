//! A passing `build` or `static-checks`, or a failing `mutation`, that failed only in tests
//! that the core saw fail on the run base earlier in the run (contract §6, "Tests that fail
//! on the run base"). The record rides on a `pass` statement of `build` or `static-checks`,
//! or a `fail` statement of `mutation`. As a warning it keeps the gate green for a passing
//! step and names the tests.
use crate::{Statement, StepResult, object_id};
use serde::{Deserialize, Serialize};

/// The reserved evidence name for a build that passed with tests known to fail on the run
/// base.
pub const KNOWN_BASE_FAILURES_EVIDENCE: &str = "known-base-failures";
/// The schema of the `known-base-failures` evidence.
pub const KNOWN_BASE_FAILURES_SCHEMA: &str = "adlc.known-base-failures/1";
/// The most bytes of each log that a record keeps.
pub const KNOWN_BASE_FAILURES_LOG_BYTES: usize = 16 * 1024;

/// The tests that failed at the head and that the core saw fail on the run base earlier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KnownBaseFailures {
    pub schema: String,
    /// `build` or `static-checks`, or `mutation` for the failing baseline.
    pub step: String,
    /// The git tree that the check tested.
    pub tree: String,
    /// The run base commit and its tree.
    pub base: String,
    pub base_tree: String,
    /// Each failed test command, in run order.
    pub commands: Vec<KnownBaseFailureCommand>,
}

/// One failed test command of a build that passed with known base failures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KnownBaseFailureCommand {
    pub command: String,
    pub exit: i32,
    /// The end of the head run's log.
    pub log: String,
    /// The failed tests, sorted by target and name, each once.
    pub failures: Vec<KnownBaseFailure>,
}

/// One test that failed at the head and on the run base.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KnownBaseFailure {
    /// The target as Cargo names it, or the test file for a JavaScript runner.
    pub target: String,
    pub name: String,
    /// The failure lines of the head run.
    pub lines: Vec<String>,
    /// The step whose run on the base saw the test fail: `base-proof`, `test-first`,
    /// `build` or `static-checks`.
    pub source_step: String,
    /// The log of that base run, from the run folder.
    pub source_log: String,
    /// The failure lines that the base run showed then.
    pub source_lines: Vec<String>,
    /// The result of the base run of this build check: `passed`, `same-lines` or
    /// `other-lines`.
    pub base_run: String,
    /// The exit code of the base run of this build check.
    pub base_exit: i32,
}

impl KnownBaseFailures {
    pub fn shape_problem(&self) -> Option<&'static str> {
        if self.schema != KNOWN_BASE_FAILURES_SCHEMA {
            Some("it has an unknown schema")
        } else if !matches!(self.step.as_str(), "build" | "static-checks" | "mutation") {
            Some("it names a step other than build, static-checks or mutation")
        } else if !object_id(&self.tree) || !object_id(&self.base) || !object_id(&self.base_tree) {
            Some("a tree or commit is not a full git object id")
        } else if self.commands.is_empty() {
            Some("it names no command")
        } else if self.commands.iter().any(|command| {
            command.command.trim().is_empty()
                || command.exit == 0
                || command.failures.is_empty()
                || command.log.len() > KNOWN_BASE_FAILURES_LOG_BYTES
                || !command
                    .failures
                    .windows(2)
                    .all(|pair| (&pair[0].target, &pair[0].name) < (&pair[1].target, &pair[1].name))
                || command.failures.iter().any(|failure| {
                    failure.target.trim().is_empty()
                        || failure.name.trim().is_empty()
                        || failure.lines.is_empty()
                        || failure.name.chars().any(char::is_control)
                        || !matches!(
                            failure.source_step.as_str(),
                            "base-proof" | "test-first" | "build" | "static-checks"
                        )
                        || failure.source_log.trim().is_empty()
                        || failure.source_log.len() > 512
                        || failure
                            .source_log
                            .chars()
                            .any(|c| c.is_control() || c == '`')
                        || failure
                            .source_lines
                            .iter()
                            .any(|line| line.chars().any(char::is_control))
                        || !matches!(
                            failure.base_run.as_str(),
                            "passed" | "same-lines" | "other-lines"
                        )
                        || (failure.base_run == "passed") != (failure.base_exit == 0)
                })
        }) {
            Some("a command has no failed run, no known failure or an invalid field")
        } else {
            None
        }
    }

    /// The gate and the core also check the blob digest of the entry.
    pub fn matches_statement(&self, statement: &Statement) -> bool {
        self.shape_problem().is_none()
            && valid_reference(statement)
            && statement.predicate.step == self.step
            && matches!(statement.subject.as_slice(), [change]
                if change.name == "change" && change.digest.git_tree == self.tree)
    }
}

/// Whether `statement` is a passing `build` or `static-checks` with the known-base-failures
/// warning.
pub fn built_with_known_base_failures(statement: &Statement) -> bool {
    valid_reference(statement)
}

/// The reserved evidence name occurs once, only on a `pass` statement of `build` or
/// `static-checks`, or a `fail` statement of `mutation`.
pub(crate) fn valid_reference(statement: &Statement) -> bool {
    let predicate = &statement.predicate;
    let result = match predicate.step.as_str() {
        "build" | "static-checks" => StepResult::Pass,
        "mutation" => StepResult::Fail,
        _ => return false,
    };
    predicate.result == result
        && predicate
            .evidence
            .iter()
            .filter(|entry| entry.name == KNOWN_BASE_FAILURES_EVIDENCE)
            .count()
            == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> KnownBaseFailures {
        KnownBaseFailures {
            schema: KNOWN_BASE_FAILURES_SCHEMA.into(),
            step: "build".into(),
            tree: "a".repeat(40),
            base: "b".repeat(40),
            base_tree: "c".repeat(40),
            commands: vec![KnownBaseFailureCommand {
                command: "cargo test -p shop --test api".into(),
                exit: 101,
                log: "head".into(),
                failures: vec![KnownBaseFailure {
                    target: "-p shop --test api".into(),
                    name: "lock::free".into(),
                    lines: vec!["panicked at tests/api.rs:0:0".into()],
                    source_step: "base-proof".into(),
                    source_log: "output/base-proof/run-a.log".into(),
                    source_lines: vec!["panicked at tests/api.rs:0:0".into()],
                    base_run: "passed".into(),
                    base_exit: 0,
                }],
            }],
        }
    }

    #[test]
    fn a_record_needs_a_build_tree_named_failures_and_a_valid_base_run() {
        type Edit = fn(&mut KnownBaseFailures);
        let rows: [(&str, Edit, bool); 10] = [
            ("as it is", |_| {}, true),
            (
                "a static-checks step",
                |r| r.step = "static-checks".into(),
                true,
            ),
            ("a mutation step", |r| r.step = "mutation".into(), true),
            ("a review step", |r| r.step = "review".into(), false),
            ("a short tree", |r| r.tree = "a".into(), false),
            ("no command", |r| r.commands.clear(), false),
            ("no failed test", |r| r.commands[0].failures.clear(), false),
            (
                "no head lines",
                |r| r.commands[0].failures[0].lines.clear(),
                false,
            ),
            (
                "a passed base run with another exit",
                |r| r.commands[0].failures[0].base_exit = 1,
                false,
            ),
            (
                "an unknown base run",
                |r| r.commands[0].failures[0].base_run = "never".into(),
                false,
            ),
        ];
        for (name, edit, valid) in rows {
            let mut r = record();
            edit(&mut r);
            assert_eq!(r.shape_problem().is_none(), valid, "{name}");
        }
    }
}
