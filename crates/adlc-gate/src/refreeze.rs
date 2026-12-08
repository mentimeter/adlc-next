//! Later `test-first` statements: the owner's confirmed re-freeze at build (contract §6, §10).
use crate::{checks, git};
use adlc_evidence::{Error, RefreezeEvidence, Statement, StepResult};
use std::path::Path;

/// A valid re-freeze: its reason, and the grant when the human gate policy accepted it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refrozen {
    pub reason: String,
    pub grant: Option<String>,
    /// Whether the owner confirmed a stage through the harness's native question prompt.
    pub prompt: bool,
}

/// Check each passing `test-first` after the first one against its predecessor.
/// Returns the valid re-freezes, in chain order.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    statements: &[Statement],
    data: &adlc_packs::test_data::TestData,
    findings: &mut Vec<String>,
    violations: &mut Vec<String>,
) -> Result<Vec<Refrozen>, Error> {
    let freezes: Vec<&Statement> = statements
        .iter()
        .filter(|s| s.predicate.step == "test-first" && s.predicate.result == StepResult::Pass)
        .collect();
    let mut reasons = Vec::new();
    for pair in freezes.windows(2) {
        match evidence(reader, top, change, head, pair[0], pair[1], data)? {
            Ok(reason) => reasons.push(reason),
            // A failed re-freeze that claims the human gate policy is a policy decision
            // that is not allowed: it fails in `warn` too (contract §10).
            Err(why) if claims_policy(reader, top, change.run, pair[1]) => violations.push(format!(
                "The human gate policy froze the tests again, but its re-freeze evidence {why}; a person must decide in a new run."
            )),
            Err(why) => findings.push(format!(
                "A later test-first statement froze the tests again, but its re-freeze evidence {why}; restart the run with the corrected tests, or freeze them again with the owner's confirmation at build."
            )),
        }
    }
    Ok(reasons)
}

/// Whether the `refreeze` evidence of `later` holds a `policy` key, whatever its shape.
fn claims_policy(reader: &dyn git::GitRead, top: &Path, run: &str, later: &Statement) -> bool {
    checks::evidence_blob(reader, top, run, later, "refreeze")
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|value| value.get("policy").is_some())
}

fn commit(statement: &Statement) -> Option<&adlc_evidence::Digest> {
    let changes: Vec<_> = statement
        .subject
        .iter()
        .filter(|s| s.name == "change")
        .collect();
    match changes.as_slice() {
        [change] => Some(&change.digest),
        _ => None,
    }
}

/// The tests that a `test-first` statement at `commit` froze, as the gate derives them for
/// any freeze: the test and test data files that the change adds or edits from `merge`.
pub(crate) fn frozen_paths(
    top: &Path,
    merge: &str,
    commit: &str,
    test_data: &adlc_packs::test_data::TestData,
) -> Result<Vec<String>, Error> {
    let diff = adlc_signals::diff_between(top, merge, commit).map_err(|_| {
        git::error(
            "Cannot read frozen test objects; fetch the test-first commits.",
            git::HISTORY_NEXT,
        )
    })?;
    let globs = adlc_packs::steps::may_write_test_first();
    Ok(diff
        .files
        .iter()
        .filter(|f| f.status != adlc_signals::Status::Deleted)
        .filter(|f| {
            globs.iter().any(|g| adlc_paths::glob::matches(g, &f.path)) || test_data.covers(&f.path)
        })
        .map(|f| f.path.clone())
        .collect())
}

/// `Ok(Ok(refrozen))` for valid evidence; `Ok(Err(why))` names the problem.
fn evidence(
    reader: &dyn git::GitRead,
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    earlier: &Statement,
    later: &Statement,
    test_data: &adlc_packs::test_data::TestData,
) -> Result<Result<Refrozen, &'static str>, Error> {
    let Some(bytes) = checks::evidence_blob(reader, top, change.run, later, "refreeze") else {
        return Ok(Err("is missing or does not match the statement"));
    };
    let Ok(data) = serde_json::from_slice::<RefreezeEvidence>(&bytes) else {
        return Ok(Err("is not readable"));
    };
    if let Some(problem) = data.shape_problem() {
        return Ok(Err(problem));
    }
    let (Some(before), Some(after)) = (commit(earlier), commit(later)) else {
        return Ok(Err("belongs to a statement without one change subject"));
    };
    if data.previous != before.git_commit || data.head != after.git_commit {
        return Ok(Err("names other test-first commits"));
    }
    let resolve = |digest| checks::matching_subject(top, change, head, digest, false, None);
    let (Some(before), Some(after)) = (resolve(before)?, resolve(after)?) else {
        return Ok(Err(
            "names test-first commits outside this pull request's history",
        ));
    };
    // The tests frozen at the earlier statement, as the gate derives them for any freeze.
    let merge = git::merge_base(top, change.base, &before)?;
    let paths = frozen_paths(top, &merge, &before, test_data)?;
    let old = adlc_evidence::regular_blobs(top, &before, &paths)?;
    let new = adlc_evidence::regular_blobs(top, &after, &paths)?;
    let mut changed = Vec::new();
    for path in &paths {
        let Some(old) = old.get(path) else {
            continue;
        };
        match new.get(path) {
            None => return Ok(Err("hides a deleted frozen test")),
            Some(new) if new != old => changed.push((path.clone(), old.clone(), new.clone())),
            Some(_) => {}
        }
    }
    let mut files: Vec<String> = changed.iter().map(|(path, _, _)| path.clone()).collect();
    files.sort();
    if files != data.files {
        return Ok(Err("names other files than the frozen tests that changed"));
    }
    if adlc_evidence::refreeze_digest(&changed) != data.digest {
        return Ok(Err("has a digest that does not match the change"));
    }
    let ticket = format!(".adlc/changes/{}/ticket.json", change.run);
    for path in [".adlc/config.json", ticket.as_str()] {
        if git::file(top, &before, path)? != git::file(top, &after, path)? {
            return Ok(Err("covers a change to the frozen config or ticket"));
        }
    }
    // A policy re-freeze keeps the diff that the model approver read, and never covers
    // a test file that the change itself added (contract §10).
    if let Some(policy) = &data.policy {
        let at_base = adlc_evidence::regular_blobs(top, &merge, &files)?;
        if files.iter().any(|file| !at_base.contains_key(file)) {
            return Ok(Err(
                "lets the human gate policy freeze again a test file that the change added",
            ));
        }
        if adlc_evidence::refreeze_cut_diff(top, &before, &after, &files) != policy.diff {
            return Ok(Err("has a policy diff that does not match the change"));
        }
    }
    Ok(Ok(Refrozen {
        reason: data.reason,
        grant: data.policy.map(|policy| policy.grant),
        prompt: data.source.as_deref() == Some(adlc_evidence::REFREEZE_SOURCE_PROMPT),
    }))
}
