//! The boundary of a move onto a newer base (contract §10, "A move onto a newer base").
//!
//! Checks count only the statements after the last `base-move` statement. This module checks
//! the move record itself: that its newer base is in the pull request's history, and that it
//! names the run's last `test-first` before the move, or none when no `test-first` passed.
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
    let before: Vec<(&str, bool, &str)> = statements[..moved - 1]
        .iter()
        .map(|s| {
            (
                s.predicate.step.as_str(),
                s.predicate.result == StepResult::Pass,
                s.subject
                    .first()
                    .map_or("", |subject| subject.digest.git_commit.as_str()),
            )
        })
        .collect();
    if let Some(why) = test_first_problem(&before, record.test_first.as_deref()) {
        problem(why);
        return Ok(());
    }
    Ok(())
}

/// What is wrong with the `testFirst` that a move record names, given the statements before the
/// move as (step, passed, subject commit). The record names the last passing `test-first` after
/// the move before it, and names none exactly when no `test-first` passed there.
pub fn test_first_problem(
    before: &[(&str, bool, &str)],
    named: Option<&str>,
) -> Option<&'static str> {
    let segment = &before[adlc_evidence::after_base_move(before.iter().map(|(step, ..)| *step))..];
    let earlier = segment
        .iter()
        .rfind(|(step, passed, _)| *step == "test-first" && *passed)
        .map(|(.., commit)| *commit);
    match (earlier, named) {
        (None, None) => None,
        (Some(earlier), Some(named)) if earlier == named => None,
        (None, Some(_)) => {
            Some("names a test-first commit, but no test-first passed before the move")
        }
        (Some(_), None) => {
            Some("names no test-first commit, but the run's test-first passed before the move")
        }
        (Some(_), Some(_)) => {
            Some("names another test-first commit than the run's last test-first before the move")
        }
    }
}
