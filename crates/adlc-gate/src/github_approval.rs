//! The GitHub author's approval of a retroactive run (contract §10, "GitHub approval of a
//! retroactive run"). A plan approval with `Adlc-Approver: github` counts only when the
//! trusted base allows it, `planApproval.retroactive` is the plan's only approval gate, and
//! the host confirms that a person, not a bot, opened the pull request. Any doubt fails closed.
use crate::Comments;
use serde_json::Value;

/// The facts of the gated pull request that the check reads.
pub(crate) struct Host<'a> {
    pub(crate) comments: &'a dyn Comments,
    pub(crate) pr: u64,
}

/// Why the author's approval of a retroactive run does not count, or `Ok` when it counts.
/// `approval_gates` are the plan's approval gates; `changed` the paths that the pull request
/// changes.
pub(crate) fn check(
    ticket: &Value,
    table: Option<&adlc_signals::gates::Effective>,
    approval_gates: &[String],
    changed: &[String],
    no_new_test_plan: bool,
    host: &Host<'_>,
) -> Result<(), String> {
    if no_new_test_plan {
        return Err("the plan uses `- No new test:`, so a person must approve it".into());
    }
    if approval_gates != [adlc_signals::gates::RETROACTIVE] {
        return Err("the plan has other plan-approval gates than planApproval.retroactive".into());
    }
    if !adlc_signals::gates::github_approval(table, changed) {
        return Err("the trusted base keeps planApproval.retroactive with a person".into());
    }
    if ticket.get("retroactive").is_none() {
        return Err("the run is not a retroactive run".into());
    }
    let pull = &ticket["retroactive"]["owner"]["pullRequest"];
    if pull["number"]
        .as_u64()
        .is_some_and(|number| number != host.pr)
    {
        return Err("the run recorded another pull request".into());
    }
    let author = host
        .comments
        .pull_request(host.pr)
        .map_err(|e| {
            format!(
                "the host did not report the pull request author ({})",
                e.message
            )
        })?
        .author;
    if author.bot || author.login.ends_with("[bot]") {
        return Err(format!("the pull request author {} is a bot", author.login));
    }
    if let Some(recorded) = pull["author"].as_str()
        && !recorded.eq_ignore_ascii_case(&author.login)
    {
        return Err(format!(
            "the run recorded the author {recorded}, but {} opened the pull request",
            author.login
        ));
    }
    Ok(())
}
