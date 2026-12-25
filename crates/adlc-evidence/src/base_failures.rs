//! Test failures that the core verified on the run base (contract §6, "Tests that fail the
//! same way on the run base"). The record rides only on a `pass` statement of `build` or
//! `static-checks`, or a `fail` statement of `mutation`.
use crate::{Statement, StepResult, object_id};
use serde::{Deserialize, Serialize};

pub const BASE_FAILURES_EVIDENCE: &str = "base-test-failures";
pub const BASE_FAILURES_SCHEMA: &str = "adlc.base-test-failures/1";
/// The most bytes of each log that the record keeps, from the end of the log.
pub const BASE_FAILURES_LOG_BYTES: usize = 16 * 1024;

/// The verified base failures of one check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaseFailures {
    pub schema: String,
    /// `build` or `static-checks`, or `mutation` when its unmutated baseline failed in the
    /// same tests.
    pub step: String,
    /// The git tree that the check tested.
    pub tree: String,
    /// The run base commit that the core ran the same command on, and its tree.
    pub base: String,
    pub base_tree: String,
    /// Each failed test command, in run order.
    pub commands: Vec<BaseFailureCommand>,
}

/// One test command that failed only in tests that fail the same way on the run base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaseFailureCommand {
    pub command: String,
    /// The exit codes of the run at the tree and of the run on the base.
    pub exit: i32,
    pub base_exit: i32,
    /// The failed tests, sorted by target and name, each once.
    pub tests: Vec<BaseFailedTest>,
    /// The end of each log.
    pub log: String,
    pub base_log: String,
}

/// A failed test with its normalized failure lines, the same on both sides.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaseFailedTest {
    /// The target as Cargo names it, such as `-p shipping --test api`.
    pub target: String,
    pub name: String,
    pub lines: Vec<String>,
}

impl BaseFailures {
    pub fn shape_problem(&self) -> Option<&'static str> {
        if self.schema != BASE_FAILURES_SCHEMA {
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
                || command.base_exit == 0
                || command.tests.is_empty()
                || !command
                    .tests
                    .windows(2)
                    .all(|pair| (&pair[0].target, &pair[0].name) < (&pair[1].target, &pair[1].name))
                || command.tests.iter().any(|test| {
                    test.target.trim().is_empty()
                        || test.name.trim().is_empty()
                        || test.lines.is_empty()
                })
                || command.log.len() > BASE_FAILURES_LOG_BYTES
                || command.base_log.len() > BASE_FAILURES_LOG_BYTES
        }) {
            Some("a command has no failed run, no failed test or too long a log")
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

/// Whether `statement` is a `build` or `static-checks` that failed only in tests that fail the
/// same way on the run base. Such a step built or checked its tree, and it passes.
pub fn built_with_base_failures(statement: &Statement) -> bool {
    matches!(statement.predicate.step.as_str(), "build" | "static-checks")
        && failed_on_base(statement)
}

/// Whether `statement` is a `build` or `static-checks` statement that passed, or a `mutation`
/// statement that failed, only in tests that fail the same way on the run base, with its one
/// record.
pub fn failed_on_base(statement: &Statement) -> bool {
    valid_reference(statement)
}

/// The end of `text`, at most [`BASE_FAILURES_LOG_BYTES`] long.
pub fn base_failures_log(text: &str) -> String {
    let mut start = text.len().saturating_sub(BASE_FAILURES_LOG_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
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
            .filter(|entry| entry.name == BASE_FAILURES_EVIDENCE)
            .count()
            == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> BaseFailures {
        BaseFailures {
            schema: BASE_FAILURES_SCHEMA.into(),
            step: "build".into(),
            tree: "a".repeat(40),
            base: "b".repeat(40),
            base_tree: "c".repeat(40),
            commands: vec![BaseFailureCommand {
                command: "cargo test -p shop --test api".into(),
                exit: 101,
                base_exit: 101,
                tests: vec![BaseFailedTest {
                    target: "-p shop --test api".into(),
                    name: "lock::free".into(),
                    lines: vec!["thread 'lock::free' (0) panicked at tests/api.rs:0:0:".into()],
                }],
                log: "log".into(),
                base_log: "base".into(),
            }],
        }
    }

    #[test]
    fn a_record_needs_failed_runs_on_both_sides_and_named_tests() {
        type Edit = fn(&mut BaseFailures);
        let rows: [(&str, Edit, bool); 9] = [
            ("as it is", |_| {}, true),
            (
                "a static-checks step",
                |r| r.step = "static-checks".into(),
                true,
            ),
            ("a passed step", |r| r.step = "review".into(), false),
            ("a short tree", |r| r.tree = "a".into(), false),
            ("no command", |r| r.commands.clear(), false),
            ("a passed base run", |r| r.commands[0].base_exit = 0, false),
            ("no failed test", |r| r.commands[0].tests.clear(), false),
            (
                "no failure lines",
                |r| r.commands[0].tests[0].lines.clear(),
                false,
            ),
            (
                "a repeated test",
                |r| {
                    let test = r.commands[0].tests[0].clone();
                    r.commands[0].tests.push(test);
                },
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
