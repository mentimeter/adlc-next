//! Keeps the run's check settings current with origin's default branch (contract §6, "The
//! run's config").
//!
//! The run's checks read `.adlc/config.json` at the run's config commit. The run starts with
//! its base. When the clone's tracking ref of origin's default branch holds a newer commit with
//! a different config, the core records that commit at the next `next`, `done` or `answer`, with
//! no question. The config comes from the default branch, never from the run's own branch, so a
//! run cannot loosen its own checks. The gate reads the config of the pull request's base, which
//! is that same branch.

use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState, RunStatus},
};
use serde_json::json;
use std::path::Path;

fn short(oid: &str) -> &str {
    &oid[..oid.len().min(12)]
}

/// Why the core keeps the current config commit instead of `text`, the config of a newer
/// commit. `None` when the checks can read `text`.
fn unusable(text: &str) -> Option<String> {
    let checks = [
        adlc_packs::config::check_test_settings(text).err(),
        adlc_packs::config::step_budget_from(text).err(),
        adlc_packs::config::ci_checks_from(text).err(),
        adlc_packs::config::repository_checks_from(text).err(),
    ];
    checks.into_iter().flatten().next().map(|e| e.message)
}

/// Moves the run's config commit to the tip of origin's default branch when that tip contains
/// the current config commit and changes `.adlc/config.json`. Returns a notice for the reply
/// when the run's config changed, or when the newer config cannot be used.
///
/// It never refuses: a run whose newer config the core cannot read keeps the config it has.
pub(crate) fn follow_default_branch(repo: &Repo, dir: &Path, st: &RunState) -> Option<String> {
    if st.status != RunStatus::Open || st.eval || st.retroactive.is_some() {
        return None;
    }
    follow(repo, dir, st).unwrap_or(None)
}

fn follow(repo: &Repo, dir: &Path, st: &RunState) -> Result<Option<String>, Refusal> {
    let Some(base_ref) = crate::signals::load(dir)?.and_then(|signals| signals.base_ref) else {
        return Ok(None);
    };
    if !crate::publication::has_origin(repo)? {
        return Ok(None);
    }
    let Some((tracking, _)) = crate::signals::default_branch(&repo.top, &base_ref)? else {
        return Ok(None);
    };
    let Some(tip) = crate::rebase::commit_of(&repo.top, &tracking)? else {
        return Ok(None);
    };
    let current = adlc_packs::changes::config_base(dir)
        .map_err(|e| Refusal::new("state-io", e.message, e.next))?;
    if tip == current || !crate::signals::is_ancestor(&repo.top, &current, &tip)? {
        return Ok(None);
    }
    let before = crate::signals::commit_config(&repo.top, &current, "run's config commit")?;
    let after = crate::signals::commit_config(&repo.top, &tip, "default branch commit")?;
    // A default branch without a config gives the checks nothing to read: keep the current one.
    if before == after || after.is_none() {
        return Ok(None);
    }
    let branch = tracking.trim_start_matches("refs/remotes/");
    if let Some(text) = &after
        && let Some(why) = unusable(&String::from_utf8_lossy(text))
    {
        return Ok(Some(format!(
            "The run keeps its check settings from .adlc/config.json at {}. The newer config at {} on {branch} has a problem: {why}",
            short(&current),
            short(&tip)
        )));
    }
    adlc_packs::changes::record_config_base(&repo.top, dir, &tip)
        .map_err(|e| Refusal::new("state-io", e.message, e.next))?;
    let _ = state::append_log(
        dir,
        &json!({"ts": crate::engine::now_millis(), "event": "config-followed",
                "from": current, "to": tip, "run": st.run}),
    );
    Ok(Some(format!(
        "The run's checks now read .adlc/config.json at {}, the tip of {branch}. Its config changed after {}.",
        short(&tip),
        short(&current)
    )))
}
