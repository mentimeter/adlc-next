//! The GitHub approval of existing work (contract §10, "GitHub approval of existing
//! work"). A plan approval with `Adlc-Approver: github` counts only when the trusted base
//! allows it, `planApproval.existing-work` is the plan's only approval gate, and the host
//! confirms each approver that the run recorded. Any doubt fails closed.
use crate::{Comments, bots::HOST_NEXT, git};
use adlc_evidence::{Change, Error};
use serde_json::Value;
use std::collections::BTreeMap;

/// One review of a pull request, as the host reports it, in the host's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub login: String,
    /// The host marks the account as a bot.
    pub bot: bool,
    /// `APPROVED`, `CHANGES_REQUESTED`, `DISMISSED`, `COMMENTED` or `PENDING`.
    pub state: String,
    /// The commit that the review is on.
    pub commit: String,
}

/// GitHub lists at most this many pages of 100 reviews here.
const MAX_PAGES: u64 = 3;

pub(crate) fn read_github(github: &adlc_evidence::GitHub, pr: u64) -> Result<Vec<Review>, Error> {
    let invalid = || {
        git::error(
            "GitHub returned an invalid pull request review; rerun the job.",
            HOST_NEXT,
        )
    };
    let repo = github.repository();
    let mut reviews = Vec::new();
    for page in 1..=MAX_PAGES {
        let value = github
            .api_call(
                "GET",
                &format!("/repos/{repo}/pulls/{pr}/reviews?per_page=100&page={page}"),
                None,
            )
            .map_err(|e| git::error(e.message, HOST_NEXT))?;
        let entries = value.as_array().ok_or_else(invalid)?;
        for entry in entries {
            reviews.push(Review {
                login: entry["user"]["login"]
                    .as_str()
                    .ok_or_else(invalid)?
                    .to_string(),
                bot: entry["user"]["type"] == "Bot",
                state: entry["state"].as_str().ok_or_else(invalid)?.to_string(),
                commit: entry["commit_id"].as_str().unwrap_or_default().to_string(),
            });
        }
        if entries.len() < 100 {
            return Ok(reviews);
        }
    }
    Err(git::error(
        "The pull request has more reviews than the gate reads.",
        "Ask a person to approve the plan in a new run.",
    ))
}

/// The facts of the gated pull request that the check reads.
pub(crate) struct Host<'a> {
    pub(crate) comments: &'a dyn Comments,
    pub(crate) pr: u64,
}

/// Why a GitHub approval of existing work does not count, or `Ok` when it counts.
/// `change` names the run and the trusted base; `approval_gates` are the plan's approval
/// gates; `changed` the paths that the pull request changes.
pub(crate) fn check(
    top: &std::path::Path,
    change: Change<'_>,
    ticket: &Value,
    table: Option<&adlc_signals::gates::Effective>,
    approval_gates: &[String],
    changed: &[String],
    host: &Host<'_>,
) -> Result<(), String> {
    if approval_gates != [adlc_signals::gates::EXISTING_WORK] {
        return Err(
            "the plan has other plan-approval gates than planApproval.existing-work".into(),
        );
    }
    if !adlc_signals::gates::github_approval(table, changed) {
        return Err("the trusted base keeps planApproval.existing-work with a person".into());
    }
    let work = &ticket["existingWork"];
    let owner = &work["owner"];
    if owner["kind"] != "pr-approvers" {
        return Err("the run recorded no approvers of the head".into());
    }
    if owner["pullRequest"]["number"].as_u64() != Some(host.pr) {
        return Err("the run recorded the approvals of another pull request".into());
    }
    let (Some(head), Some(patch)) = (work["head"].as_str(), work["patchId"].as_str()) else {
        return Err("the run recorded no head and patch id".into());
    };
    let recorded: Vec<&str> = owner["approvers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|approver| approver["login"].as_str())
        .collect();
    if recorded.is_empty() {
        return Err("the run recorded no approvers".into());
    }
    let unread = |e: Error| format!("the host did not report the reviews ({})", e.message);
    let author = host.comments.pull_request(host.pr).map_err(unread)?.author;
    let reviews = host.comments.reviews(host.pr).map_err(unread)?;
    // The latest decisive review of each person, in the host's order.
    let mut latest: BTreeMap<String, &Review> = BTreeMap::new();
    for review in &reviews {
        if review.bot
            || review.login.ends_with("[bot]")
            || review.login.eq_ignore_ascii_case(&author.login)
            || !["APPROVED", "CHANGES_REQUESTED", "DISMISSED"].contains(&review.state.as_str())
        {
            continue;
        }
        latest.insert(review.login.to_ascii_lowercase(), review);
    }
    if let Some(review) = latest
        .values()
        .find(|review| review.state == "CHANGES_REQUESTED")
    {
        return Err(format!("{} requested changes", review.login));
    }
    for login in recorded {
        let Some(review) = latest.get(&login.to_ascii_lowercase()) else {
            return Err(format!("{login} has no approval on the host"));
        };
        if review.state != "APPROVED" {
            return Err(format!("the latest review of {login} is not an approval"));
        }
        if review.commit != head && !same_patch(top, change, &review.commit, patch) {
            return Err(format!(
                "{login} approved a commit with another patch than the run's"
            ));
        }
    }
    Ok(())
}

/// Whether `commit` holds the run's patch: its own patch from its merge-base with the
/// trusted base has the patch id `patch`. A commit that is not here does not.
fn same_patch(top: &std::path::Path, change: Change<'_>, commit: &str, patch: &str) -> bool {
    let Ok(commit) = git::resolve(top, commit) else {
        return false;
    };
    let Ok(merge) = git::merge_base(top, change.base, &commit) else {
        return false;
    };
    let own = Change {
        base: &merge,
        run: change.run,
    };
    adlc_evidence::subject(top, &commit, Some(own))
        .is_ok_and(|subject| subject.patch_id.as_deref() == Some(patch))
}
