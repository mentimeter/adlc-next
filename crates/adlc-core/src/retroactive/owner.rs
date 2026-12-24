use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) fn login_valid(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && !login.starts_with('-')
        && !login.ends_with('-')
        && !login.contains("--")
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The line that says the run pushes commits to another author's pull request. `owner` is
/// the owner record of the retroactive state; `runner` is the login of the user of the
/// core's GitHub token. `None` when the run has no open pull request, when either login is
/// unknown or malformed, or when the pull request author is the runner.
pub fn push_line(owner: &Value, runner: Option<&str>) -> Option<String> {
    let author = owner["pullRequest"]["author"]
        .as_str()
        .filter(|login| login_valid(login))?;
    let runner = runner.filter(|login| login_valid(login))?;
    (!author.eq_ignore_ascii_case(runner))
        .then(|| format!("This run pushes commits to the branch of {author}'s pull request."))
}

/// Decides only from read facts. Network and response parsing are outside this function.
/// `host.samePatch` lists reviewed commits that carry the same patch as `head`.
pub fn decide(host: &Value, head: &str, branch: &str, read_at: &str) -> Value {
    let mut result = json!({"kind":"runner", "head":head, "readAt":read_at});
    let early = if host["token"] != true {
        Some("no-token")
    } else if host["githubOrigin"] != true {
        Some("no-github-origin")
    } else if host["status"] == "not-found" {
        Some("head-not-pushed")
    } else if host["status"] != "ok" {
        Some("host-error")
    } else {
        None
    };
    if let Some(reason) = early {
        result["reason"] = json!(reason);
        return result;
    }
    let matching: Vec<_> = host["pullRequests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|pr| {
            pr["state"] == "open"
                && pr["headBranch"] == branch
                && pr["headRepo"]
                    .as_str()
                    .zip(host["repository"].as_str())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        })
        .collect();
    if matching.len() != 1 {
        result["reason"] = json!(if matching.is_empty() {
            "no-open-pull-request"
        } else {
            "several-pull-requests"
        });
        return result;
    }
    let pr = matching[0];
    result["pullRequest"] = json!({"number":pr["number"],"url":pr["url"],"headSha":pr.get("headSha").unwrap_or(&json!(head)),"draft":pr["draft"]});
    // The pull request author settles the plan approval of a retroactive run (contract §6).
    if let Some(author) = pr["author"].as_str().filter(|login| login_valid(login)) {
        result["pullRequest"]["author"] = json!(author);
    }
    if host["reviewPages"]
        .as_array()
        .is_some_and(|pages| pages.len() >= 3 && pages[2] == 100)
    {
        result["reason"] = json!("too-many-reviews");
        return result;
    }
    let mut latest: BTreeMap<String, &Value> = BTreeMap::new();
    let mut bad_login = false;
    for review in host["reviews"].as_array().into_iter().flatten() {
        let Some(login) = review["login"].as_str() else {
            bad_login = true;
            continue;
        };
        if review["userType"] == "Bot"
            || login.ends_with("[bot]")
            || pr["author"]
                .as_str()
                .is_some_and(|author| login.eq_ignore_ascii_case(author))
        {
            continue;
        }
        if !login_valid(login) {
            bad_login = true;
            continue;
        }
        if !["APPROVED", "CHANGES_REQUESTED", "DISMISSED"]
            .contains(&review["state"].as_str().unwrap_or(""))
        {
            continue;
        }
        let key = login.to_ascii_lowercase();
        if latest.get(&key).is_none_or(|old| {
            (
                review["submittedAt"].as_str(),
                review["submittedOrder"].as_u64(),
                review["id"].as_u64(),
            ) > (
                old["submittedAt"].as_str(),
                old["submittedOrder"].as_u64(),
                old["id"].as_u64(),
            )
        }) {
            latest.insert(key, review);
        }
    }
    // Commits whose own patch from their merge-base equals the run's patch id: a clean
    // rebase of the approved work. The caller fills this from local objects only.
    let same_patch: &[Value] = host["samePatch"].as_array().map_or(&[], Vec::as_slice);
    let mut approvers = Vec::new();
    let mut stale = Vec::new();
    let mut changes = Vec::new();
    for review in latest.values() {
        let entry =
            json!({"login":review["login"],"reviewId":review["id"],"commit":review["commit"]});
        if review["state"] == "CHANGES_REQUESTED" {
            changes.push(entry);
        } else if review["state"] == "APPROVED" {
            if review["commit"] == head || same_patch.contains(&review["commit"]) {
                approvers.push(entry);
            } else {
                stale.push(entry);
            }
        }
    }
    if approvers.is_empty() {
        result["reason"] = json!(if bad_login && latest.is_empty() {
            "host-error"
        } else {
            "no-approval-of-head"
        });
    } else {
        result["kind"] = json!("pr-approvers");
    }
    for (name, count, mut entries) in [
        ("approvers", "approverCount", approvers),
        ("staleApprovers", "staleApproverCount", stale),
        ("changesRequested", "changesRequestedCount", changes),
    ] {
        result[count] = json!(entries.len());
        entries.truncate(20);
        if name != "approvers" || result["kind"] == "pr-approvers" {
            result[name] = json!(entries);
        }
    }
    result
}
