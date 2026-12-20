//! A built-in mutator that failed to initialize twice, before it could run.
use crate::{Statement, StepResult, object_id};
use serde::{Deserialize, Serialize};

pub const MUTATION_TOOL_ERROR_EVIDENCE: &str = "mutation-tool-error";
pub const MUTATION_TOOL_ERROR_SCHEMA: &str = "adlc.mutation-tool-error/1";
pub const MUTATION_TOOL_ERROR_REASON: &str =
    "ADLC could not initialize its built-in mutation engine.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MutationToolErrorKind {
    BuiltinMutatorInit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MutationToolErrorStage {
    PackAsset,
    MutatorLoad,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MutationToolError {
    pub schema: String,
    pub kind: MutationToolErrorKind,
    pub stage: MutationToolErrorStage,
    pub pack: String,
    pub attempts: u8,
    pub reason: String,
    pub tree: String,
    pub restoration_verified: bool,
    pub prior_completed: u64,
    pub prior_pending: u64,
}

impl MutationToolError {
    pub fn shape_problem(&self) -> Option<&'static str> {
        if self.schema != MUTATION_TOOL_ERROR_SCHEMA || self.reason != MUTATION_TOOL_ERROR_REASON {
            Some("the schema or reason is unknown")
        } else if self.attempts != 2 || !self.restoration_verified {
            Some("two attempts and verified restoration are required")
        } else if !object_id(&self.tree) {
            Some("the tree is not a full git object id")
        } else if self.pack.len() > 64
            || !self.pack.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
        {
            Some("the pack id is invalid")
        } else {
            None
        }
    }

    /// The gate also checks the blob digest, signature and pull request subject.
    pub fn matches_statement(&self, statement: &Statement) -> bool {
        self.shape_problem().is_none()
            && valid_reference(statement)
            && matches!(statement.subject.as_slice(), [change]
                if change.name == "change" && change.digest.git_tree == self.tree)
    }
}

/// The reserved evidence name can only occur on this specific not-run result.
pub(crate) fn valid_reference(statement: &Statement) -> bool {
    let predicate = &statement.predicate;
    predicate.step == "mutation"
        && matches!(&predicate.result, StepResult::NotRun { reason } if reason == MUTATION_TOOL_ERROR_REASON)
        && !predicate
            .evidence
            .iter()
            .any(|entry| entry.name == "mutation")
        && predicate
            .evidence
            .iter()
            .filter(|entry| entry.name == MUTATION_TOOL_ERROR_EVIDENCE)
            .count()
            == 1
}
