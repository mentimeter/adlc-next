//! A resolution round: the run checks only an edited conflict resolution of its certified
//! change (contract §6, "Conflict resolutions after the certificate").
//!
//! A certified run's pull request got a merge conflict with the default branch. The author
//! resolved it, by a merge or a rebase, and wrote new lines in the resolution. `next` on the
//! run's branch then adopts the resolution instead of asking for a new run: ADLC appends a
//! `resolution` statement after the certificate and queues `build`, `static-checks`,
//! `mutation` and `review`. Review has one reviewer, which reads only the resolution, and
//! mutation checks only the lines that the resolution added. No plan approval runs again.

use crate::{feedback, git, refusal::Refusal, reopen, signing, state, steps::StepTable};
use adlc_evidence::{
    PREDICATE_TYPE, RESOLUTION_EVIDENCE, RESOLUTION_SCHEMA, RESOLUTION_STEP, STATEMENT_TYPE,
    Statement, StepResult, Subject, Tool,
    resolution::{Kind, Resolution, Tier},
};
use serde_json::json;

/// The edited resolution at HEAD of the finished, certified run `run`, with the certified
/// commit, the number of feedback rounds and the tip of origin's default branch. `None` when
/// the run has none: its chain does not end with a certificate, HEAD is the certified commit,
/// or HEAD holds no merge resolution, a mechanical one or one that changes other files.
fn edited(repo: &git::Repo, run: &str) -> Option<(Resolution, String, u64, String)> {
    let entries = adlc_evidence::checked_chain(&repo.top, run).ok()?;
    let (certified, rounds) = reopen::certified_in(&entries).ok()?;
    let head = crate::statements::head(repo).ok()?;
    if head == certified {
        return None;
    }
    // Only a merge can take a resolution round: a rebase rewrote the run's own commits, which
    // the run's evidence names. Plain commits are a feedback round's to adopt.
    let parents =
        crate::retroactive::local::read(&repo.top, &["rev-list", "--parents", "-n", "1", &head])
            .ok()?;
    let [_, _, second] = parents.split_whitespace().collect::<Vec<_>>()[..] else {
        return None;
    };
    let second = second.to_owned();
    let find = |tip: String| {
        adlc_evidence::resolution::find(&repo.top, &certified, &head, &tip)
            .ok()
            .flatten()
            .map(|found| (found, tip))
    };
    // The local tip of origin's default branch usually holds the merged commit. Origin is
    // asked only when it does not.
    let local = reopen::local_default(&repo.top)
        .filter(|tip| crate::signals::is_ancestor(&repo.top, &second, tip).unwrap_or(false));
    let (found, tip) = match local {
        Some(tip) => find(tip),
        None => reopen::default_tip(&repo.top).and_then(find),
    }?;
    (found.tier == Tier::Edited && found.kind == Kind::Merge && found.commit == head)
        .then_some((found, certified, rounds, tip))
}

/// Opens a resolution round for the finished run `run` when HEAD holds an edited conflict
/// resolution of its certified change. Returns whether it opened one. Any other run is left
/// as it is, and so is a run with uncommitted changes or without a recorded pull request.
pub(crate) fn start(repo: &git::Repo, run: &str, table: &StepTable) -> Result<bool, Refusal> {
    // Most finished runs have no resolution: they take no lock here.
    if edited(repo, run).is_none() {
        return Ok(false);
    }
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    start_locked(repo, run, table)
}

/// [`start`] for a caller that already holds the run lock and has saved the finished state.
pub(crate) fn start_locked(
    repo: &git::Repo,
    run: &str,
    table: &StepTable,
) -> Result<bool, Refusal> {
    let dir = state::run_dir(&repo.common_dir, run);
    let mut st = state::load(&repo.common_dir, run)?;
    if st.eval || st.status != state::RunStatus::Finished {
        return Ok(false);
    }
    let Some((found, certified, rounds, tip)) = edited(repo, run) else {
        return Ok(false);
    };
    let Ok((number, recorded_head)) = feedback::recorded(&dir, run) else {
        return Ok(false);
    };
    if crate::statements::require_clean(repo, "next", ("", "")).is_err() {
        return Ok(false);
    }
    let previous = reopen::latest_round(&dir);
    let mut round = json!({
        "schema": reopen::ROUND_SCHEMA,
        "run": run,
        "round": rounds,
        "pullRequest": {"number": number, "headSha": recorded_head},
        "base": certified,
        "head": found.commit,
        "untrusted": true,
        "items": [],
        "replay": found.merged,
        "defaultTip": tip,
        "resolution": {
            "kind": found.kind.as_str(),
            "commit": found.commit,
            "diff": found.diff,
            "conflicted": found.conflicted,
            "added": found.added,
        },
    });
    // The owner's choices on the open decisions stay as the last round knew them.
    for key in ["draftAtReopen", "decisionsAtReopen", "checksAtReopen"] {
        if let Some(value) = previous.as_ref().and_then(|round| round.get(key)) {
            round[key] = value.clone();
        }
    }
    let record = json!({
        "schema": RESOLUTION_SCHEMA,
        "run": run,
        "certified": certified,
        "commit": found.commit,
        "kind": found.kind.as_str(),
        "diff": found.diff,
        "defaultTip": tip,
        "head": found.commit,
        "round": round,
    });
    let bytes = serde_json::to_vec(&record).expect("the resolution record is JSON");
    let evidence =
        crate::statements::structured_evidence(&repo.top, run, RESOLUTION_EVIDENCE, &bytes)?;
    let statement = Statement {
        _type: STATEMENT_TYPE.into(),
        predicate_type: PREDICATE_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: adlc_evidence::subject(&repo.top, "HEAD", None)
                .map_err(signing::evidence_error)?,
        }],
        predicate: adlc_evidence::Predicate {
            eval: false,
            ticket: run.into(),
            step: RESOLUTION_STEP.into(),
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![evidence],
            tool: Tool::this_build(),
            previous: None,
            time: adlc_evidence::timestamp(),
        },
    };
    let signer = signing::for_run(repo, &st, None)?.signer;
    let commit = adlc_evidence::append_local(&repo.top, run, statement, &signer)
        .map_err(signing::evidence_error)?;
    let event = json!({
        "source": "run",
        "resolution": found.commit,
        "kind": found.kind.as_str(),
    });
    reopen::finish(repo, &mut st, table, &mut round, &commit, event, false)?;
    Ok(true)
}
