//! The run's local history stays linear: a merge commit past the run base refuses `run-merge`
//! (contract §7.2, "Rules for `done`: a merge in an open run"). Only ADLC adds an update
//! from the default branch, after the certificate (contract §9.1, "Update merges").
use crate::refusal::Refusal;
use std::path::Path;

/// Refuses `run-merge` when HEAD holds a merge commit past the point the run checks from: the
/// run base, or the head that the latest feedback round adopted. A retroactive run certifies
/// commits that exist, so it is not checked.
pub(crate) fn check(top: &Path, dir: &Path, retroactive: bool) -> Result<(), Refusal> {
    check_at(top, dir, None, retroactive)
}

/// [`check`] at the open step `step` of run `run`. At `pull-request`, a merge that
/// `resolution::find` accepts over the certified commit is a conflict resolution, not a
/// stray merge in an open run (contract §6, "Conflict resolutions after the certificate").
pub(crate) fn check_at_step(
    top: &Path,
    dir: &Path,
    run: &str,
    step: &str,
    retroactive: bool,
) -> Result<(), Refusal> {
    check_at(top, dir, Some((run, step)), retroactive)
}

fn check_at(
    top: &Path,
    dir: &Path,
    at: Option<(&str, &str)>,
    retroactive: bool,
) -> Result<(), Refusal> {
    if retroactive {
        return Ok(());
    }
    if let Some((run, "pull-request")) = at
        && let Ok(head) = crate::retroactive::local::read(top, &["rev-parse", "HEAD"])
        && let Some(certified) = crate::pull_request_step::certified_commit(top, run)
        && let Some(tip) = crate::reopen::default_tip(top)
        && let Ok(Some(found)) = adlc_evidence::resolution::find(top, &certified, &head, &tip)
        && found.tier != adlc_evidence::resolution::Tier::Outside
    {
        return Ok(());
    }
    let Some(since) = since(dir)? else {
        return Ok(());
    };
    if adlc_evidence::batched_rev(top, "HEAD")
        .and_then(|head| adlc_evidence::linear_ancestry(top, &head, &since, 256))
        .unwrap_or(false)
    {
        return Ok(());
    }
    let merges = crate::retroactive::local::read(
        top,
        &[
            "rev-list",
            "--merges",
            "--reverse",
            &format!("{since}..HEAD"),
            "--",
        ],
    )?;
    let Some(merge) = merges.lines().next() else {
        return Ok(());
    };
    let before = crate::retroactive::local::read(top, &["rev-parse", &format!("{merge}^1")])?;
    Err(refusal(merge, before.trim()))
}

/// The refusal for the merge commit `merge`, whose first parent is `before`.
pub(crate) fn refusal(merge: &str, before: &str) -> Refusal {
    Refusal::new(
        "run-merge",
        format!(
            "The run branch holds the merge commit {merge}. A merge, such as a git pull of the default branch, puts code that is not part of the change into the run's diff, so review would check it."
        ),
        format!(
            "Ask the owner to reset the run branch to the commit before the merge with `git reset --keep {before}`, then make again any commit that came after the merge. To take a newer base during build, the owner moves the run with adlc-next move. ADLC adds an update from the default branch itself when the run closes."
        ),
    )
}

/// The commit that the check starts from: the head that the latest feedback round adopted, or
/// its certified commit, else the run base. `None` when the run has no recorded base.
fn since(dir: &Path) -> Result<Option<String>, Refusal> {
    if let Some(round) = crate::reopen::latest_round(dir)
        && let Some(commit) = round["head"].as_str().or(round["base"].as_str())
    {
        return Ok(Some(commit.to_owned()));
    }
    Ok(crate::signals::load(dir)?.and_then(|signals| signals.base))
}

/// Whether `commit` is an update merge over the certified commit `certified`: ADLC's
/// close-time merge, or a person's update of origin's branch after the certificate (contract
/// §9.3, "The run branch"). It fetches origin's default branch when origin answers in time.
pub(crate) fn updates_certified(top: &Path, commit: &str, certified: &str) -> bool {
    commit != certified
        && crate::reopen::default_tip(top).is_some_and(|tip| {
            adlc_evidence::is_update_merge(top, commit, certified, &tip).unwrap_or(false)
        })
}
