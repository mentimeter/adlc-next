//! The boundary of a move onto a newer base (contract §10, "A move onto a newer base").
//!
//! Checks count only the statements after the last `base-move` statement. This module checks
//! the move record itself: that its newer base is in the pull request's history, and that it
//! names the run's last `test-first` before the move.
use crate::{checks, git};
use adlc_evidence::{BASE_MOVE_EVIDENCE, BaseMoveRecord, Error, Statement, StepResult};
use std::path::Path;

/// Adds a finding for each problem of the last move in `statements`. `moved` is the index of
/// the first statement after the last `base-move` statement, or 0 without one.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    statements: &[Statement],
    moved: usize,
    findings: &mut Vec<String>,
) -> Result<(), Error> {
    let Some(boundary) = moved.checked_sub(1).and_then(|at| statements.get(at)) else {
        return Ok(());
    };
    let mut problem = |why: &str| {
        findings.push(format!(
            "The run moved onto a newer base, but its base-move record {why}; stop the run and start a new one on the current default branch."
        ));
    };
    let Some(record) = checks::evidence_blob(reader, top, change.run, boundary, BASE_MOVE_EVIDENCE)
        .and_then(|bytes| serde_json::from_slice::<BaseMoveRecord>(&bytes).ok())
    else {
        problem("is missing, unreadable or does not match the statement");
        return Ok(());
    };
    if let Some(why) = record.shape_problem() {
        problem(why);
        return Ok(());
    }
    if !matches!(boundary.subject.as_slice(), [subject] if subject.digest.git_commit == record.to) {
        problem("names another newer base than the statement");
        return Ok(());
    }
    // The newer base is a commit of the pull request's history.
    let to = git::resolve(top, &record.to).ok();
    if to.as_deref() != Some(record.to.as_str()) || !git::is_ancestor(top, &record.to, head)? {
        problem("names a newer base outside this pull request's history");
        return Ok(());
    }
    // The record names the last freeze before the move.
    let earlier = statements[..moved - 1]
        .iter()
        .rfind(|s| s.predicate.step == "test-first" && s.predicate.result == StepResult::Pass)
        .and_then(|s| s.subject.first())
        .map(|subject| subject.digest.git_commit.as_str());
    if earlier != Some(record.test_first.as_str()) {
        problem("names another test-first commit than the run's last test-first before the move");
        return Ok(());
    }
    Ok(())
}
