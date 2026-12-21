//! A mutation step that ran no mutant because the run's mutation mode was off (contract §6,
//! "Mutation: off"). No mutant ran, so the result is never a pass.
use crate::{MUTATION_TOOL_ERROR_EVIDENCE, Statement, StepResult, object_id};
use serde::{Deserialize, Serialize};

pub const MUTATION_OFF_EVIDENCE: &str = "mutation-off";
pub const MUTATION_OFF_SCHEMA: &str = "adlc.mutation-off/1";
pub const MUTATION_OFF_REASON: &str = "Mutation testing was off for this run.";

/// The settings that can turn mutation off: the owner's words for the run, the personal
/// setting, the repository setting, the default, or the eval policy.
pub const MUTATION_OFF_SOURCES: &[&str] = &["run", "personal", "repository", "default", "eval"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MutationOff {
    pub schema: String,
    /// The setting that turned mutation off, one of [`MUTATION_OFF_SOURCES`].
    pub source: String,
    /// The tree of the statement.
    pub tree: String,
    /// The mutants that the preview listed.
    pub mutants: u64,
    /// The files that the preview listed mutants on.
    pub files: u64,
}

impl MutationOff {
    pub fn shape_problem(&self) -> Option<&'static str> {
        if self.schema != MUTATION_OFF_SCHEMA {
            Some("the schema is unknown")
        } else if !MUTATION_OFF_SOURCES.contains(&self.source.as_str()) {
            Some("the source is unknown")
        } else if !object_id(&self.tree) {
            Some("the tree is not a full git object id")
        } else {
            None
        }
    }

    /// The record fits `statement`: a not-run mutation statement of the same tree, with this
    /// evidence once and no mutation result. Only an eval statement can name the eval policy.
    /// The gate also checks the blob digest, the signature and the actor.
    pub fn matches_statement(&self, statement: &Statement) -> bool {
        let predicate = &statement.predicate;
        self.shape_problem().is_none()
            && (self.source == "eval") == predicate.eval
            && predicate.step == "mutation"
            && matches!(&predicate.result, StepResult::NotRun { reason } if reason == MUTATION_OFF_REASON)
            && !predicate
                .evidence
                .iter()
                .any(|entry| entry.name == "mutation" || entry.name == MUTATION_TOOL_ERROR_EVIDENCE)
            && predicate
                .evidence
                .iter()
                .filter(|entry| entry.name == MUTATION_OFF_EVIDENCE)
                .count()
                == 1
            && matches!(statement.subject.as_slice(), [change]
                if change.name == "change" && change.digest.git_tree == self.tree)
    }
}
