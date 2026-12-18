//! A person's waiver of a `not-run` step (contract 9.2 and 9.3).
use crate::{EvidenceRef, Statement, StepResult, read_chain, sha, statement};
use std::path::Path;

/// The step name of a waiver statement.
pub const WAIVER_STEP: &str = "not-run-waiver";

/// The prefix of a waiver's only evidence entry: `waived:<step>`.
pub const WAIVED_PREFIX: &str = "waived:";

/// The checked steps that a person can waive when they did not run.
pub const WAIVABLE_STEPS: &[&str] = &[
    "test-first",
    "base-proof",
    "build",
    "static-checks",
    "mutation",
    "review",
    "second-opinion",
    "visual-check",
];

/// The step and the not-run statement digest that a waiver names. A waiver has
/// exactly one evidence entry, `waived:<step>`, for a waivable step. Any other
/// shape gives none.
pub fn waived(evidence: &[EvidenceRef]) -> Option<(&str, &str)> {
    let [entry] = evidence else {
        return None;
    };
    let step = entry.name.strip_prefix(WAIVED_PREFIX)?;
    WAIVABLE_STEPS
        .contains(&step)
        .then_some((step, entry.digest.as_str()))
}

/// What a waiver of `step` would bind now.
#[derive(Debug, Clone, PartialEq)]
pub struct WaiverTarget {
    /// The waiver's only evidence entry.
    pub evidence: EvidenceRef,
    /// The reason of the `not-run` statement that the waiver binds.
    pub reason: String,
    /// The commit of an existing waiver of the same statement, if any.
    pub existing: Option<String>,
}

/// Finds the latest statement of `step` in the chain. It must be `not-run`.
/// Returns none when the step has no statement or its latest statement is not
/// `not-run`.
pub fn waiver_target(
    repo: &Path,
    ticket: &str,
    step: &str,
) -> Result<Option<WaiverTarget>, crate::Error> {
    let entries = read_chain(repo, ticket)?;
    let mut target = None;
    let mut existing = None;
    for (commit, bytes) in &entries {
        let st: Statement = statement::decode(commit, bytes)?;
        if st.predicate.step == step {
            existing = None;
            target = match st.predicate.result {
                StepResult::NotRun { reason } => Some((
                    EvidenceRef {
                        name: format!("{WAIVED_PREFIX}{step}"),
                        digest: sha::digest(bytes),
                    },
                    reason,
                )),
                _ => None,
            };
        } else if st.predicate.step == WAIVER_STEP
            && let Some((evidence, _)) = &target
            && waived(&st.predicate.evidence) == Some((step, evidence.digest.as_str()))
        {
            existing = Some(commit.clone());
        }
    }
    Ok(target.map(|(evidence, reason)| WaiverTarget {
        evidence,
        reason,
        existing,
    }))
}
