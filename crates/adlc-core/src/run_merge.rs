//! An open run keeps its own history linear (contract §7.2, "Rules for `done`: a merge in an
//! open run"). A merge commit made after `start` brings other changes, such as an update from
//! the default branch, into the diff that the run's checks and review read. The core refuses it
//! and names the commit to remove. An update from the default branch that waits on origin's
//! branch is not a local merge: the core adds it after the certificate (§9.3, "The run branch").

use crate::git::{Repo, git_read};
use crate::refusal::Refusal;
use crate::state::RunState;
use std::path::Path;

/// Refuses `run-merge` when the run branch holds a merge commit after the commit where the
/// run started. A retroactive run checks existing work, and its own rules handle merges.
pub(crate) fn check(repo: &Repo, dir: &Path, st: &RunState) -> Result<(), Refusal> {
    if st.retroactive.is_some() {
        return Ok(());
    }
    // Read the recorded bases without writing: `check_state` already checked them.
    let recorded = crate::signals::load(dir)?.map(|signals| (signals.start_head, signals.base));
    let saved = st
        .signal_base
        .as_ref()
        .map(|base| (base.start_head.clone(), base.base.clone()));
    let from = match recorded
        .or(saved)
        .and_then(|(start_head, base)| start_head.or(base))
    {
        Some(from) => from,
        // A run without recorded signals keeps its base in the run folder.
        None => match crate::signals::trusted_run_base(repo, st)? {
            Some(base) => base,
            None => return Ok(()),
        },
    };
    check_from(&repo.top, &from)
}

/// Refuses `run-merge` when `from..HEAD` holds a merge commit. The message names the oldest.
pub(crate) fn check_from(top: &Path, from: &str) -> Result<(), Refusal> {
    let merges = git_read(
        top,
        &[
            "rev-list",
            "--merges",
            "--topo-order",
            "--reverse",
            &format!("{from}..HEAD"),
            "--",
        ],
    )?;
    let Some(merge) = merges.lines().next() else {
        return Ok(());
    };
    let before = git_read(top, &["rev-parse", "--verify", &format!("{merge}^1")])?;
    let before = before.trim();
    Err(refusal(merge, before, merges.lines().count()))
}

fn refusal(merge: &str, before: &str, count: usize) -> Refusal {
    let short = |oid: &str| oid.chars().take(12).collect::<String>();
    let more = if count > 1 {
        format!(" It is the oldest of {count} merge commits.")
    } else {
        String::new()
    };
    Refusal::new(
        "run-merge",
        format!(
            "The run branch holds the merge commit {} after the run started.{more} A merge brings changes that are not part of this run, such as an update from the default branch, into the diff that the checks and review read.",
            short(merge)
        ),
        format!(
            "Ask the owner to remove the merge from the local branch: `git rebase --onto {before} {merge}` replays the later commits onto the commit before the merge, and `git reset --keep {before}` does it when no commit follows the merge. Then call done. An update from the default branch can stay on origin's branch: the core adds it after the certificate. To build on a newer base, the owner runs `adlc-next move` while build is open."
        ),
    )
}
