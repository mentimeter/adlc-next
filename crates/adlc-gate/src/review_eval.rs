//! A pull request that changes team rules needs a review eval in its chain
//! (contract §10, "Team rule changes"). The eval report is `review-eval`
//! evidence of the passing `review` statement, so the run's signer signed it.
use crate::{checks, git};
use adlc_evidence::{Statement, StepResult};
use adlc_packs::team_rules;
use std::path::Path;

/// The evidence name of a review eval report.
pub(crate) const EVIDENCE: &str = "review-eval";

/// Whether the team rule text differs between `base` and `head`. Unreadable
/// rules count as a change, so the gate never skips the check by mistake.
pub(crate) fn rules_changed(top: &Path, base: &str, head: &str) -> bool {
    let read = |rev: &str| {
        team_rules::every(top, rev).and_then(|files| team_rules::read(top, rev, &files))
    };
    match (read(base), read(head)) {
        (Ok(before), Ok(after)) => before.guides != after.guides,
        _ => true,
    }
}

/// Add a finding when team rules changed and no passing `review` or
/// `second-opinion` statement has a review eval that passed or warned, of its
/// own tree and of the team rule text of `head`.
pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    base: &str,
    head: &str,
    statements: &[Statement],
    findings: &mut Vec<String>,
) {
    if !rules_changed(top, base, head) {
        return;
    }
    let reviews: Vec<&Statement> = statements
        .iter()
        .filter(|statement| {
            matches!(
                statement.predicate.step.as_str(),
                "review" | "second-opinion"
            ) && statement.predicate.result == StepResult::Pass
        })
        .collect();
    if reviews.is_empty() {
        // A change to REVIEW.md or a file it imports raises trust-root-change, so
        // its run has a second-opinion statement to carry the eval.
        findings.push(
            "review-eval-missing: This pull request changes team rules, but its chain has no passing review or second-opinion statement with a review eval; finish the run's review steps with a current adlc-next.".into(),
        );
        return;
    }
    // (whether the statement carries an eval, its problem)
    let problems: Vec<(bool, &str)> = reviews
        .iter()
        .filter_map(|statement| {
            let carries = statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == EVIDENCE);
            evidence(reader, top, run, statement)
                .and_then(|()| current_rules(top, head, statement))
                .err()
                .map(|why| (carries, why))
        })
        .collect();
    if problems.len() == reviews.len() {
        findings.push(format!(
            "review-eval-missing: This pull request changes team rules, but no passing review or second-opinion statement records a passing review eval (the latest {}); run the review step again with a current adlc-next so it records the review eval, or ask the owner to decide on its outcome.",
            problems
                .iter()
                .rfind(|(carries, _)| *carries)
                .or(problems.last())
                .map_or("has none", |(_, why)| *why)
        ));
    }
}

/// An eval judges the team rule text of its statement's commit. It counts only
/// while `head` still has that text. Rules that cannot be read count as changed.
fn current_rules(top: &Path, head: &str, statement: &Statement) -> Result<(), &'static str> {
    let [change] = statement.subject.as_slice() else {
        return Err("has no single change subject");
    };
    if rules_changed(top, &change.digest.git_commit, head) {
        return Err("records a review eval of team rules that changed after it");
    }
    Ok(())
}

fn evidence(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statement: &Statement,
) -> Result<(), &'static str> {
    if !statement
        .predicate
        .evidence
        .iter()
        .any(|entry| entry.name == EVIDENCE)
    {
        return Err("has no review-eval evidence");
    }
    let bytes = checks::evidence_blob(reader, top, run, statement, EVIDENCE)
        .ok_or("has review-eval evidence that is missing or does not match the statement")?;
    let report: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| "has review-eval evidence that is not readable")?;
    if report["schema"] != "adlc.review-eval/1" {
        return Err("has review-eval evidence with an unknown schema");
    }
    let [change] = statement.subject.as_slice() else {
        return Err("has no single change subject");
    };
    if report["head"].as_str() != Some(change.digest.git_tree.as_str()) {
        return Err("has a review eval of another tree");
    }
    match report["outcome"].as_str() {
        Some("pass" | "warn") => Ok(()),
        _ => Err("records a review eval that did not pass (block, needs-owner or partial)"),
    }
}
