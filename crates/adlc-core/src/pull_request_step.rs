//! The read-only check after certification. Only the owner can merge.
use crate::{
    refusal::Refusal,
    settings::Settings,
    state::{self, Question},
    steps::{CheckCtx, Outcome, Step},
};
use adlc_evidence::{GitHub, Secret};
use serde_json::{Value, json};
use std::path::Path;
mod planning_host;
mod team_host;
pub(crate) use team_host::{PlanPull, team_host_error};

pub(crate) fn instruction(dir: &Path, fallback: String, draft: bool) -> String {
    let Some(pull) = crate::team_review::stored(dir).and_then(|review| review.draft) else {
        return if draft {
            fallback.replacen("`gh pr create ", "`gh pr create --draft ", 1)
        } else {
            fallback
        };
    };
    let ready = if draft {
        ". Leave it as a draft".into()
    } else {
        format!(", then run `gh pr ready {}`", pull.number)
    };
    format!(
        "Team review opened pull request #{} ({}). Explain the change and its checks: run `gh pr edit {} --body \"<description>\"` with the description inline{ready}. Keep the head at the certified commit. Do not merge. Call done so the core can check the open pull request.",
        pull.number, pull.url, pull.number,
    )
}

#[derive(Debug, Clone)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub head_ref: String,
    pub head_sha: String,
    pub state: String,
    pub merged: bool,
    pub body: String,
}

#[cfg(test)]
#[path = "../tests/support/pull_server.rs"]
mod host_fixture;
pub trait PullRequests {
    fn for_commit(&self, sha: &str) -> Result<Vec<PullRequest>, Refusal>;
    fn planning_for_commit(&self, _sha: &str) -> Result<Vec<Value>, Refusal> {
        Err(host_error("This host cannot read planning metadata."))
    }
    fn review_page(&self, _number: u64, _page: u8) -> Result<Vec<Value>, Refusal> {
        Err(host_error("This host cannot read reviews."))
    }
}
pub struct GitHubPullRequests(GitHub);
fn host_error(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "pull-request-host",
        message,
        "Set GH_TOKEN to a GitHub read token (for example from `gh auth token`), check GITHUB_API_URL and origin, then call done. Pass the pull request description inline with --body \"<description>\".",
    )
}
impl GitHubPullRequests {
    pub fn from_env(top: &Path) -> Result<Self, Refusal> {
        Self::connect(top, host_error, "A GitHub read token is missing.")
    }

    fn connect(
        top: &Path,
        error: impl Fn(String) -> Refusal,
        missing_token: &str,
    ) -> Result<Self, Refusal> {
        let token = std::env::var("GH_TOKEN")
            .ok()
            .filter(|t| !t.is_empty())
            .or_else(|| std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.is_empty()))
            .ok_or_else(|| error(missing_token.into()))?;
        let repository = read_git(top, &["remote", "get-url", "origin"])
            .ok()
            .and_then(|url| repository_from_origin(&url))
            .or_else(|| std::env::var("GITHUB_REPOSITORY").ok())
            .ok_or_else(|| {
                error("Cannot find the GitHub repository; set origin or GITHUB_REPOSITORY.".into())
            })?;
        GitHub::new(
            std::env::var("GITHUB_API_URL").unwrap_or_else(|_| "https://api.github.com".into()),
            repository,
            Secret::new(token),
        )
        .map(Self)
        .map_err(|_| error("Cannot configure the GitHub pull-request check.".into()))
    }
}
impl PullRequests for GitHubPullRequests {
    fn planning_for_commit(&self, sha: &str) -> Result<Vec<Value>, Refusal> {
        self.planning_pulls(sha)
    }
    fn review_page(&self, number: u64, page: u8) -> Result<Vec<Value>, Refusal> {
        self.planning_reviews(number, page)
    }
    fn for_commit(&self, sha: &str) -> Result<Vec<PullRequest>, Refusal> {
        if !valid_commit(sha) {
            return Err(certificate_error());
        }
        let value = self
            .0
            .api_call(
                "GET",
                &format!(
                    "/repos/{}/commits/{sha}/pulls?per_page=100",
                    self.0.repository()
                ),
                None,
            )
            .map_err(|_| host_error("GitHub pull-request lookup failed."))?;
        let parse = |v: &Value| -> Option<PullRequest> {
            let state = v["state"].as_str()?;
            if !["open", "closed"].contains(&state) {
                return None;
            }
            let merged = if let Some(merged) = v.get("merged") {
                merged.as_bool()?
            } else {
                match v.get("merged_at")? {
                    Value::Null => false,
                    Value::String(time) if !time.is_empty() => true,
                    _ => return None,
                }
            };
            Some(PullRequest {
                number: v["number"].as_u64()?,
                url: v["html_url"].as_str()?.into(),
                head_ref: v["head"]["ref"].as_str()?.into(),
                head_sha: v["head"]["sha"].as_str()?.into(),
                state: state.into(),
                merged,
                body: match &v["body"] {
                    Value::Null => String::new(),
                    Value::String(body) => body.clone(),
                    _ => return None,
                },
            })
        };
        let values = value
            .as_array()
            .ok_or_else(|| host_error("GitHub returned an invalid pull-request list."))?;
        let mut pulls = Vec::new();
        for value in values {
            let repository = value["head"]["repo"]["full_name"]
                .as_str()
                .ok_or_else(|| host_error("GitHub returned no head repository."))?;
            if !repository.eq_ignore_ascii_case(self.0.repository()) {
                continue;
            }
            pulls.push(
                parse(value)
                    .ok_or_else(|| host_error("GitHub returned invalid pull-request fields."))?,
            );
        }
        Ok(pulls)
    }
}
pub fn repository_from_origin(url: &str) -> Option<String> {
    let path = [
        "git@github.com:",
        "https://github.com/",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<_> = path.split('/').collect();
    (parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && ![".", ".."].contains(part)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        }))
    .then(|| path.into())
}
fn read_git(top: &Path, args: &[&str]) -> Result<String, Refusal> {
    let mut command = adlc_evidence::git_read_command(top).map_err(|e| host_error(e.next))?;
    let output = command
        .args(args)
        .output()
        .map_err(|_| host_error("Cannot run git; install git and retry."))?;
    if !output.status.success() {
        return Err(host_error("Cannot read the run branch from git."));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}
pub fn step() -> Step {
    Step {
        id: "pull-request",
        instruction: "Explain the change and its checks in an inline description. Run `gh pr create --head <branch> --title \"…\" --body \"<description>\"`, using the run's branch. For an empty description, run `gh pr edit --body \"<description>\"` on the run's branch. Pass the description inline; this step may write no file and cannot use heredocs. Keep the head at the certified commit. Do not merge. Call done so the core can check the open pull request. If the pull request already has a title or description, keep them; ask the owner before changing either.",
        may_write: &[],
        why: "The reviewed change needs an open pull request with a description, waiting for its owner.",
        check,
        dispatch: None,
    }
}
fn not_ready(message: impl Into<String>, next: impl Into<String>) -> Outcome {
    let mut next = next.into();
    if !next.contains("inline") {
        next.push_str(" Pass the pull request description inline with --body \"<description>\".");
    }
    Outcome::NotReady {
        message: message.into(),
        next,
    }
}

fn valid_commit(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64)
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn certificate_error() -> Refusal {
    Refusal::new(
        "pull-request-certificate",
        "The certificate has no valid subject commit.",
        "Restore the certificate with a full lowercase hexadecimal commit, then call done. Pass any pull request description inline with --body \"<description>\".",
    )
}
pub fn check(ctx: &CheckCtx) -> Outcome {
    if !ctx.on_done {
        return not_ready(
            "The pull request has not been checked.",
            "Call done to check the pull request.",
        );
    }
    let settings = match Settings::load_for_run(ctx.eval.is_some()) {
        Ok(settings) => settings,
        Err(error) => return not_ready(error.message, error.next),
    };
    if ctx
        .eval
        .map_or(settings.pull_request_hold, |m| m.holds_pull_request())
    {
        return Outcome::Pass;
    }
    match GitHubPullRequests::from_env(ctx.top) {
        Ok(host) => check_with(ctx, &host, &settings),
        Err(error) => not_ready(error.message, error.next),
    }
}
pub fn check_with(ctx: &CheckCtx, host: &dyn PullRequests, settings: &Settings) -> Outcome {
    if !ctx.on_done {
        return not_ready(
            "The pull request has not been checked.",
            "Call done to check the pull request.",
        );
    }
    if ctx
        .eval
        .map_or(settings.pull_request_hold, |m| m.holds_pull_request())
    {
        return Outcome::Pass;
    }
    let result = || -> Result<Outcome, Refusal> {
        let state: Value = serde_json::from_slice(
            &std::fs::read(ctx.state_dir.join("state.json"))
                .map_err(|_| host_error("Restore the run's state.json, then call done."))?,
        )
        .map_err(|_| host_error("Restore the run's state.json, then call done."))?;
        let branch = state["branch"]
            .as_str()
            .ok_or_else(|| host_error("Check out a named branch and start a new run."))?;
        let chain = adlc_evidence::read_chain(ctx.top, ctx.run)
            .map_err(|e| Refusal::new("evidence", e.message, e.next))?;
        let statement: adlc_evidence::Statement = chain
            .last()
            .and_then(|(_, bytes)| serde_json::from_slice(bytes).ok())
            .ok_or_else(|| host_error("Finish certification before checking the pull request."))?;
        if !["certificate", "minimal"].contains(&statement.predicate.step.as_str()) {
            return Ok(not_ready(
                "The run is not certified yet.",
                "Finish the checked steps and certificate, then call done.",
            ));
        }
        let certified = statement
            .subject
            .first()
            .map(|subject| subject.digest.git_commit.as_str())
            .filter(|sha| valid_commit(sha))
            .ok_or_else(certificate_error)?;
        let head = read_git(ctx.top, &["rev-parse", "HEAD"])?;
        let branch_head = read_git(ctx.top, &["rev-parse", &format!("refs/heads/{branch}")])?;
        if head != certified || branch_head != certified {
            return Ok(not_ready(
                "HEAD moved after the certificate.",
                format!(
                    "Restore the certified commit {certified} on {branch} (review changes before git reset), or start a new run; then call done."
                ),
            ));
        }
        let pulls = host.for_commit(certified)?;
        let matching: Vec<_> = pulls.iter().filter(|p| p.head_ref == branch).collect();
        let Some(pr) = matching
            .iter()
            .find(|p| p.state == "open" && !p.merged)
            .copied()
            .or_else(|| matching.iter().find(|p| p.merged).copied())
        else {
            return Ok(not_ready(
                "No pull request has this run's branch as its head.",
                format!(
                    "Run `gh pr create --head {branch} --title \"…\" --body \"<description>\"` with the description inline, then call done."
                ),
            ));
        };
        if pr.merged {
            return Ok(Outcome::Ask {
                questions: vec![Question {
                    id: "pull-request-merged".into(),
                    text: format!(
                        "Pull request {} was merged. Stop this run and inspect the merged change.",
                        pr.number
                    ),
                    options: vec!["stop".into()],
                    recommended: None,
                    reason: None,
                }],
            });
        }
        if pr.head_sha != certified {
            return Ok(not_ready(
                "The pull request head differs from the certified commit.",
                format!(
                    "Ask the owner to restore origin's `{branch}` at `{certified}` with a push, then call done."
                ),
            ));
        }
        if pr.body.trim().is_empty() {
            return Ok(not_ready(
                "The pull request description is empty.",
                format!(
                    "Run `gh pr edit {} --body \"<description>\"` with the description inline, then call done.",
                    pr.number
                ),
            ));
        }
        let record = json!({"schema":"adlc.pull-request/1","number":pr.number,"url":pr.url,"headRef":pr.head_ref,"headSha":pr.head_sha});
        let recorded = std::fs::read(ctx.state_dir.join("pull-request.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .is_some_and(|old| old["number"] == pr.number && old["headSha"] == pr.head_sha);
        std::fs::write(
            ctx.state_dir.join("pull-request.json"),
            format!("{record}\n"),
        )
        .map_err(|_| host_error("Make the run folder writable, then call done."))?;
        if !recorded {
            state::append_log(
                ctx.state_dir,
                &json!({"event":"pull-request","number":pr.number,"url":pr.url}),
            )
            .map_err(|_| host_error("Make log.jsonl writable, then call done."))?;
        }
        Ok(Outcome::Pass)
    }();
    match result {
        Ok(outcome) => outcome,
        Err(error) => not_ready(error.message, error.next),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::git;
    fn host(server: &host_fixture::Server) -> GitHubPullRequests {
        GitHubPullRequests(
            GitHub::new(
                server.url.clone(),
                "example/project".into(),
                Secret::new(["synthetic", "read"].join("-")),
            )
            .unwrap(),
        )
    }
    #[test]
    fn fork_pr_with_the_same_branch_does_not_match() {
        let server = host_fixture::Server::new();
        let sha = "a".repeat(40);
        server.open(&sha);
        server.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"change","sha":sha,"repo":{"full_name":"other/project"}},"state":"open","merged_at":null,"body":"Description"}]));
        assert!(host(&server).for_commit(&sha).unwrap().is_empty());
    }
    #[test]
    fn draft_open_pr_passes_and_repository_comparison_ignores_case() {
        let repo = crate::testutil::temp_repo("draft-pull-request");
        git(&repo, &["symbolic-ref", "HEAD", "refs/heads/main"]).unwrap();
        git(
            &repo,
            &[
                "commit",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                "Synthetic base",
            ],
        )
        .unwrap();
        let server = host_fixture::Server::new();
        let sha = git(&repo, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        server.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"main","sha":sha,"repo":{"full_name":"EXAMPLE/Project"}},"state":"open","draft":true,"merged_at":null,"body":"Description"}]));
        let dir = repo.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("state.json"), r#"{"branch":"main"}"#).unwrap();
        let run = "T-0000000000000000000000000A";
        adlc_evidence::close_run(&adlc_evidence::CloseRun {
            repo: &repo,
            ticket: run,
            branch: Some("main"),
            signals: &[],
            signer: &adlc_evidence::Signer::Unsigned,
        });
        assert_eq!(
            check_with(
                &CheckCtx {
                    eval: None,
                    top: &repo,
                    run,
                    state_dir: &dir,
                    answers: &[],
                    on_done: true
                },
                &host(&server),
                &Settings::default()
            ),
            Outcome::Pass
        );
        assert!(server.requests.lock().unwrap()[0].contains("/pulls?per_page=100"));
    }
    #[test]
    fn api_commit_requires_full_lowercase_hex_before_lookup() {
        let server = host_fixture::Server::new();
        for sha in [
            "a".repeat(39),
            "A".repeat(40),
            "g".repeat(64),
            "../other".into(),
        ] {
            assert!(host(&server).for_commit(&sha).is_err(), "{sha}");
        }
        assert!(server.requests.lock().unwrap().is_empty());
        for sha in ["a".repeat(40), "b".repeat(64)] {
            assert!(host(&server).for_commit(&sha).is_ok());
        }
    }
}
