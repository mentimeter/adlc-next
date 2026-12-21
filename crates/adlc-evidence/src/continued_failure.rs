//! A build failure that the owner chose to carry through the remaining safe phases
//! (contract §6, "Build failure: fix or continue"). The record makes no check pass: it rides
//! only on a `fail` statement of `build`, or of `mutation` when mutation could not run its
//! baseline on that same failed tree.
use crate::{Statement, StepResult, object_id};
use serde::{Deserialize, Serialize};

pub const CONTINUED_FAILURE_EVIDENCE: &str = "build-failure-continued";
pub const CONTINUED_FAILURE_SCHEMA: &str = "adlc.build-failure-continued/1";
/// The most bytes of the failure summary that the record keeps.
pub const CONTINUED_FAILURE_SUMMARY_BYTES: usize = 4 * 1024;
/// The most bytes of the owner's reply that the record keeps.
pub const CONTINUED_FAILURE_REPLY_BYTES: usize = 1024;
/// The most failed test names that the record keeps.
pub const CONTINUED_FAILURE_TESTS_LIMIT: usize = 200;

/// One build or mutation failure carried forward after the owner chose `continue`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContinuedFailure {
    pub schema: String,
    /// `build`, or `mutation` when mutation could not complete on that same failed tree.
    pub step: String,
    /// The git tree that failed.
    pub tree: String,
    /// The run base commit at the time of the failure.
    pub base: String,
    /// The refusal cause, such as `test-failed` or `check-failed`, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// The failed tests, sorted and deduplicated, when known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<String>,
    /// A bounded, scrubbed summary of the failure.
    pub summary: String,
    /// The owner's own words when replying `continue`, when provided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_reply: Option<String>,
}

impl ContinuedFailure {
    pub fn shape_problem(&self) -> Option<&'static str> {
        if self.schema != CONTINUED_FAILURE_SCHEMA {
            Some("it has an unknown schema")
        } else if !matches!(self.step.as_str(), "build" | "mutation") {
            Some("it names a step other than build or mutation")
        } else if !object_id(&self.tree) || !object_id(&self.base) {
            Some("a tree or commit is not a full git object id")
        } else if self.summary.trim().is_empty()
            || self.summary.len() > CONTINUED_FAILURE_SUMMARY_BYTES
        {
            Some("its summary is empty or too long")
        } else if self.tests.len() > CONTINUED_FAILURE_TESTS_LIMIT
            || !self.tests.windows(2).all(|pair| pair[0] < pair[1])
            || self.tests.iter().any(|name| name.trim().is_empty())
        {
            Some("its failed tests are unsorted, repeated or empty")
        } else if self
            .owner_reply
            .as_deref()
            .is_some_and(|reply| reply.len() > CONTINUED_FAILURE_REPLY_BYTES)
        {
            Some("its owner reply is too long")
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

/// Whether `statement` is a `build` whose failure the owner chose to carry forward. Later safe
/// steps read its tree as the checked tree, and the statement never counts as a pass.
pub fn built_with_continued_failure(statement: &Statement) -> bool {
    statement.predicate.step == "build" && failed_and_continued(statement)
}

/// Whether `statement` is a `build` or `mutation` that recorded a continued failure, with its
/// one evidence entry. The step ran and its failure is recorded; it never counts as a pass.
pub fn failed_and_continued(statement: &Statement) -> bool {
    valid_reference(statement)
}

/// Truncates `text` to at most `limit` bytes on a UTF-8 boundary.
pub fn bounded_text(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// The reserved evidence name occurs once, only on a `fail` statement of `build` or
/// `mutation`. So it can never ride on a pass.
pub(crate) fn valid_reference(statement: &Statement) -> bool {
    let predicate = &statement.predicate;
    matches!(predicate.step.as_str(), "build" | "mutation")
        && predicate.result == StepResult::Fail
        && predicate
            .evidence
            .iter()
            .filter(|entry| entry.name == CONTINUED_FAILURE_EVIDENCE)
            .count()
            == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> ContinuedFailure {
        ContinuedFailure {
            schema: CONTINUED_FAILURE_SCHEMA.into(),
            step: "build".into(),
            tree: "a".repeat(40),
            base: "b".repeat(40),
            cause: Some("test-failed".into()),
            tests: vec!["api::get".into()],
            summary: "Test command failed with exit code 101.".into(),
            owner_reply: None,
        }
    }

    #[test]
    fn a_continued_failure_record_needs_a_failed_build_or_mutation_and_summary() {
        type Edit = fn(&mut ContinuedFailure);
        let rows: [(&str, Edit, bool); 8] = [
            ("as it is", |_| {}, true),
            ("mutation incomplete", |r| r.step = "mutation".into(), true),
            ("other step", |r| r.step = "review".into(), false),
            ("short tree", |r| r.tree = "a".into(), false),
            ("empty summary", |r| r.summary.clear(), false),
            (
                "long summary",
                |r| r.summary = "x".repeat(CONTINUED_FAILURE_SUMMARY_BYTES + 1),
                false,
            ),
            (
                "repeated test",
                |r| r.tests = vec!["a".into(), "a".into()],
                false,
            ),
            (
                "long owner reply",
                |r| r.owner_reply = Some("x".repeat(CONTINUED_FAILURE_REPLY_BYTES + 1)),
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
