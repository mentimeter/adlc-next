//! Keeps the run's check settings current with origin's default branch (contract §6, "The
//! run's config").
//!
//! The run's checks read `.adlc/config.json` at the run's config commit. The run starts with
//! its base. When the clone's tracking ref of origin's default branch holds a newer commit with
//! a different config, the core records that commit at the next `next` or `done`, with no
//! question. The config comes from the default branch, never from the run's own branch, so a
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

/// Whether a config sets `test.command`.
fn has_test_command(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|config| config["test"]["command"].as_str().map(str::to_owned))
        .is_some_and(|command| !command.trim().is_empty())
}

/// Why the core keeps the current config commit instead of `after`, the config of a newer
/// commit. `before` is the current config. `None` when the checks can read `after`.
fn unusable(before: Option<&[u8]>, after: Option<&[u8]>) -> Option<String> {
    let Some(after) = after else {
        return Some("it has no .adlc/config.json.".into());
    };
    let Ok(text) = std::str::from_utf8(after) else {
        return Some(".adlc/config.json is not UTF-8 text.".into());
    };
    // Without a test command at the config commit, the checks read the run's branch for one
    // (§6, "`test-first` without a test command"). A newer config must not open that path.
    if before
        .and_then(|b| std::str::from_utf8(b).ok())
        .is_some_and(has_test_command)
        && !has_test_command(text)
    {
        return Some("it has no test.command.".into());
    }
    let mut problems = vec![
        adlc_packs::config::check_test_settings(text).err(),
        adlc_packs::config::step_budget_from(text).err(),
        adlc_packs::config::owner_after_seconds_from(text).err(),
        adlc_packs::config::ci_checks_from(text).err(),
        adlc_packs::config::repository_checks_from(text).err(),
        adlc_packs::config::mutation_runaway_minutes_from(text).err(),
    ];
    match adlc_packs::manifest::builtin() {
        Ok(packs) => problems.push(adlc_packs::config::static_checks_from(text, packs).err()),
        Err(e) => problems.push(Some(e)),
    }
    problems.into_iter().flatten().next().map(|e| e.message)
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
    let tip = match adlc_evidence::batched_rev(&repo.top, &format!("{tracking}^{{commit}}")) {
        Some(tip) => Some(tip),
        None => crate::rebase::commit_of(&repo.top, &tracking)?,
    };
    let Some(tip) = tip else {
        return Ok(None);
    };
    let current = adlc_packs::changes::config_base(dir)
        .map_err(|e| Refusal::new("state-io", e.message, e.next))?;
    if tip == current || !crate::signals::is_ancestor(&repo.top, &current, &tip)? {
        return Ok(None);
    }
    let branch = tracking.trim_start_matches("refs/remotes/");
    let keep = |why: &str| {
        format!(
            "The run keeps its check settings from .adlc/config.json at {}. The newer commit {} on {branch} has a problem: {why}",
            short(&current),
            short(&tip)
        )
    };
    let before = crate::signals::commit_config(&repo.top, &current, "run's config commit")?;
    let after = match crate::signals::commit_config(&repo.top, &tip, "default branch commit") {
        Ok(after) => after,
        Err(refusal) => return Ok(Some(keep(&refusal.message))),
    };
    if before == after {
        return Ok(None);
    }
    if let Some(why) = unusable(before.as_deref(), after.as_deref()) {
        return Ok(Some(keep(&why)));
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
