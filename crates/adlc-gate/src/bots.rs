//! Bot accounts: a dependency-only pull request by a listed host account needs no run
//! (contract §10, "Bot accounts"). Every check fails closed to the normal rules.
use crate::{
    Comments,
    git::{self, error},
    policy::BasePolicy,
};
use adlc_evidence::{Error, GitHub};
use adlc_signals::{Diff, SignalId};
use std::collections::BTreeSet;

pub(crate) const HOST_NEXT: &str =
    "Check that the job token can read the pull request and its commits, then rerun the job.";
/// GitHub's account that commits and signs the changes that apps and its web site make.
const HOST_COMMITTER: &str = "web-flow";
/// GitHub lists at most this many commits of a pull request.
const MAX_COMMITS: u64 = 250;

/// A host account, as the host API reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub login: String,
    /// The host reports the account type `Bot`.
    pub bot: bool,
}
/// A commit of the pull request, as the host API reports it. The accounts are the host's
/// links, not the names and emails in the commit object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCommit {
    pub sha: String,
    pub author: Option<Account>,
    pub committer: Option<Account>,
    /// The host verified the commit signature.
    pub verified: bool,
}
/// The facts of a pull request that the bot account rule reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    /// The account that opened the pull request.
    pub author: Account,
    /// The head commit the host reports.
    pub head: String,
    pub commits: Vec<HostCommit>,
}

fn account(value: &serde_json::Value) -> Option<Account> {
    value["login"]
        .as_str()
        .filter(|login| !login.is_empty())
        .map(|login| Account {
            login: login.into(),
            bot: value["type"] == "Bot",
        })
}

fn host_error(e: Error) -> Error {
    if e.message.starts_with(adlc_evidence::RATE_LIMIT_MESSAGE) {
        error(
            e.message,
            "Wait for the GitHub API rate limit to reset, then rerun the job.",
        )
    } else {
        error(e.message, HOST_NEXT)
    }
}

pub(crate) fn read_github(github: &GitHub, pr: u64) -> Result<PullRequest, Error> {
    let invalid = || {
        error(
            "GitHub returned an invalid pull request; rerun the job.",
            HOST_NEXT,
        )
    };
    let repo = github.repository();
    let pull = github
        .api_call("GET", &format!("/repos/{repo}/pulls/{pr}"), None)
        .map_err(host_error)?;
    let author = account(&pull["user"]).ok_or_else(invalid)?;
    let head = pull["head"]["sha"]
        .as_str()
        .ok_or_else(invalid)?
        .to_string();
    let count = pull["commits"].as_u64().ok_or_else(invalid)?;
    if count > MAX_COMMITS {
        return Err(error(
            "The pull request has more commits than GitHub lists.",
            "Squash the dependency update into fewer commits, then rerun the job.",
        ));
    }
    let mut commits = vec![];
    for page in 1..=MAX_COMMITS.div_ceil(100) {
        let value = github
            .api_call(
                "GET",
                &format!("/repos/{repo}/pulls/{pr}/commits?per_page=100&page={page}"),
                None,
            )
            .map_err(host_error)?;
        let entries = value.as_array().ok_or_else(invalid)?;
        for entry in entries {
            commits.push(HostCommit {
                sha: entry["sha"].as_str().ok_or_else(invalid)?.into(),
                author: account(&entry["author"]),
                committer: account(&entry["committer"]),
                verified: entry["commit"]["verification"]["verified"] == true,
            });
        }
        if entries.len() < 100 {
            break;
        }
    }
    if commits.len() as u64 != count {
        return Err(error(
            "GitHub listed a different number of commits than the pull request has.",
            HOST_NEXT,
        ));
    }
    Ok(PullRequest {
        author,
        head,
        commits,
    })
}

/// The result of the bot account rule.
pub(crate) enum Outcome {
    /// The rule does not apply: no list, or the diff is not dependency-only.
    Skipped,
    /// The listed account's dependency-only pull request passes without a run.
    Passed(String),
    /// The diff is dependency-only, but a check failed. The normal rules apply.
    NotApplied(String),
}

fn same_login(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

pub(crate) fn check(
    view: &git::View,
    diff: &Diff,
    policy: &BasePolicy,
    comments: &dyn Comments,
    pr: u64,
) -> Outcome {
    if policy.bot_accounts.is_empty() || !adlc_signals::dependency_only(diff) {
        return Outcome::Skipped;
    }
    let packs = match adlc_packs::manifest::builtin() {
        Ok(packs) => packs,
        Err(e) => return Outcome::NotApplied(e.message),
    };
    let is_test = |path: &str| packs.iter().any(|pack| pack.is_test(path));
    let signals = crate::checks::diff_signals(view, diff, policy, &is_test);
    let others: Vec<_> = signals
        .iter()
        .map(|signal| signal.id)
        .filter(|id| *id != SignalId::DependencyChange)
        .map(SignalId::as_str)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !others.is_empty() {
        return Outcome::NotApplied(format!(
            "the diff also raises {}",
            others
                .iter()
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !signals.contains(SignalId::DependencyChange) {
        return Outcome::Skipped;
    }
    match host_check(view, policy, comments, pr) {
        Ok(login) => Outcome::Passed(login),
        Err(reason) => Outcome::NotApplied(reason),
    }
}

fn host_check(
    view: &git::View,
    policy: &BasePolicy,
    comments: &dyn Comments,
    pr: u64,
) -> Result<String, String> {
    let pull = comments.pull_request(pr).map_err(|e| e.message)?;
    let login = pull.author.login.as_str();
    if !policy
        .bot_accounts
        .iter()
        .any(|listed| same_login(listed, login))
    {
        return Err(format!(
            "the author {} is not in gate.botAccounts",
            crate::report::name(login)
        ));
    }
    if !pull.head.eq_ignore_ascii_case(&view.head) {
        return Err("the host reports another head commit; rerun the job".into());
    }
    let merge =
        git::text(&view.path, &["merge-base", &view.base, &view.head]).map_err(|e| e.message)?;
    let local: BTreeSet<String> = git::text(
        &view.path,
        &["rev-list", &format!("{merge}..{}", view.head)],
    )
    .map_err(|e| e.message)?
    .lines()
    .map(str::to_ascii_lowercase)
    .collect();
    let hosted: BTreeSet<String> = pull
        .commits
        .iter()
        .map(|c| c.sha.to_ascii_lowercase())
        .collect();
    if local.is_empty() || local != hosted {
        return Err("the host lists other commits than the pull request history".into());
    }
    for commit in &pull.commits {
        let short = crate::report::name(commit.sha.get(..12).unwrap_or(&commit.sha));
        if !commit
            .author
            .as_ref()
            .is_some_and(|a| same_login(&a.login, login))
        {
            return Err(format!(
                "commit {short} is not authored by {}",
                crate::report::name(login)
            ));
        }
        if !commit
            .committer
            .as_ref()
            .is_some_and(|c| same_login(&c.login, login) || c.login == HOST_COMMITTER)
        {
            return Err(format!(
                "commit {short} is not committed by {} or the host",
                crate::report::name(login)
            ));
        }
        if !commit.verified {
            return Err(format!("the host did not verify commit {short}"));
        }
    }
    Ok(login.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use adlc_evidence::Secret;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Answers each request in turn with the next body, and returns the request lines.
    fn serve(
        bodies: Vec<String>,
        call: impl FnOnce(&GitHub) -> Result<PullRequest, Error>,
    ) -> (Result<PullRequest, Error>, Vec<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut lines = vec![];
            for body in bodies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 4096];
                let read = stream.read(&mut request).unwrap();
                let text = String::from_utf8_lossy(&request[..read]).to_string();
                lines.push(text.lines().next().unwrap_or_default().to_string());
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            lines
        });
        let token = ["synthetic", "-value"].concat();
        let github = GitHub::new(
            format!("http://{addr}"),
            "example/synthetic".into(),
            Secret::new(token),
        )
        .unwrap();
        let result = call(&github);
        (result, server.join().unwrap())
    }

    fn commit(sha: &str, author: serde_json::Value, verified: bool) -> serde_json::Value {
        serde_json::json!({
            "sha": sha,
            "author": author,
            "committer": {"login": "web-flow", "type": "User"},
            "commit": {"verification": {"verified": verified}},
        })
    }

    #[test]
    fn reads_the_author_head_and_commit_accounts_from_the_host() {
        let pull = serde_json::json!({
            "user": {"login": "deps-updater[bot]", "type": "Bot"},
            "head": {"sha": "b".repeat(40)},
            "commits": 2,
        });
        let commits = serde_json::json!([
            commit(
                &"a".repeat(40),
                serde_json::json!({"login": "deps-updater[bot]", "type": "Bot"}),
                true
            ),
            commit(&"b".repeat(40), serde_json::Value::Null, false),
        ]);
        let (result, lines) = serve(vec![pull.to_string(), commits.to_string()], |github| {
            read_github(github, 7)
        });
        let pull = result.unwrap();
        assert_eq!(
            pull.author,
            Account {
                login: "deps-updater[bot]".into(),
                bot: true
            }
        );
        assert_eq!(pull.head, "b".repeat(40));
        assert_eq!(pull.commits.len(), 2);
        assert!(pull.commits[0].verified);
        assert_eq!(
            pull.commits[0].committer.as_ref().unwrap().login,
            "web-flow"
        );
        assert_eq!(pull.commits[1].author, None);
        assert!(!pull.commits[1].verified);
        assert!(
            lines[0].contains("/repos/example/synthetic/pulls/7 "),
            "{lines:?}"
        );
        assert!(
            lines[1].contains("/repos/example/synthetic/pulls/7/commits?per_page=100&page=1"),
            "{lines:?}"
        );
    }

    #[test]
    fn a_commit_count_that_differs_from_the_list_is_an_error() {
        let pull = serde_json::json!({
            "user": {"login": "deps-updater[bot]", "type": "Bot"},
            "head": {"sha": "a".repeat(40)},
            "commits": 2,
        });
        let commits = serde_json::json!([commit(&"a".repeat(40), serde_json::Value::Null, true)]);
        let (result, _) = serve(vec![pull.to_string(), commits.to_string()], |github| {
            read_github(github, 7)
        });
        let error = result.unwrap_err();
        assert!(
            error.message.contains("different number of commits"),
            "{}",
            error.message
        );
    }

    #[test]
    fn too_many_commits_is_an_error_before_listing() {
        let pull = serde_json::json!({
            "user": {"login": "deps-updater[bot]", "type": "Bot"},
            "head": {"sha": "a".repeat(40)},
            "commits": 251,
        });
        let (result, lines) = serve(vec![pull.to_string()], |github| read_github(github, 7));
        assert!(
            result
                .unwrap_err()
                .message
                .contains("more commits than GitHub lists")
        );
        assert_eq!(lines.len(), 1);
    }
}
