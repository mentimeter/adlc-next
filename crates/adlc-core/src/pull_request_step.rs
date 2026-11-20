//! The read-only check after certification. Only the owner can merge.
use crate::{
    refusal::Refusal,
    settings::Settings,
    state::{self, Question},
    steps::{CheckCtx, Outcome, Step},
};
use adlc_evidence::GitHub;
#[cfg(test)]
use adlc_evidence::Secret;
use adlc_paths::config::normalize_skip_text;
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
        "Team review opened pull request #{} ({}). Explain the change and its checks: run `gh pr edit {} --body \"<description>\"` with the description inline{ready}. Never write a CI-skip marker; describe it in words instead. If the owner wrote text with a marker, ask before editing it. Keep the head at the certified commit. Do not merge. Call done so the core can check the open pull request.",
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
    pub title: String,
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
        "Set GH_TOKEN to a GitHub read token (for example from `gh auth token`), or run `gh auth login`; check GITHUB_API_URL and origin, then call done. Pass the pull request description inline with --body \"<description>\".",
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
        let origin_url = read_git(top, &["remote", "get-url", "origin"]).ok();
        let origin = origin_url.as_deref().and_then(origin_parts);
        let (api, host) =
            api_destination(origin_url.as_deref(), std::env::var("GITHUB_API_URL").ok())
                .map_err(|reason| error(reason.message().into()))?;
        let token = crate::github_token::lookup(&host, top).map_err(|reason| {
            error(format!("{missing_token} No GH_TOKEN or GITHUB_TOKEN, and `gh auth token --hostname {host}` failed: {reason}."))
        })?;
        let repository = origin
            .as_ref()
            .map(|(_, repository)| repository.clone())
            .or_else(|| std::env::var("GITHUB_REPOSITORY").ok())
            .ok_or_else(|| {
                error("Cannot find the GitHub repository; set origin or GITHUB_REPOSITORY. For GitHub Enterprise, set GITHUB_API_URL.".into())
            })?;
        GitHub::new(api, repository, token)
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
                title: v["title"].as_str()?.into(),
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
    let (host, repository) = origin_parts(url)?;
    (host == "github.com").then_some(repository)
}

#[derive(Debug, PartialEq, Eq)]
enum DestinationError {
    NeedsApiUrl,
    InvalidApiUrl,
}

impl DestinationError {
    fn message(&self) -> &'static str {
        match self {
            Self::NeedsApiUrl => {
                "Check the origin and set GITHUB_API_URL for a non-GitHub.com host before retrying."
            }
            Self::InvalidApiUrl => "Invalid GitHub API URL; check GITHUB_API_URL.",
        }
    }
}

fn api_destination(
    origin_url: Option<&str>,
    api: Option<String>,
) -> Result<(String, String), DestinationError> {
    let origin = origin_url.and_then(origin_parts);
    if needs_api_url(origin_url, origin.as_ref(), api.as_deref()) {
        return Err(DestinationError::NeedsApiUrl);
    }
    let host = token_host(
        origin.as_ref().map(|(host, _)| host.as_str()),
        api.as_deref(),
    )
    .ok_or(DestinationError::InvalidApiUrl)?;
    Ok((api.unwrap_or_else(|| "https://api.github.com".into()), host))
}

pub(crate) fn verification_destination(top: &Path) -> Result<(String, String), &'static str> {
    let origin_url = read_git(top, &["remote", "get-url", "origin"]).ok();
    api_destination(origin_url.as_deref(), std::env::var("GITHUB_API_URL").ok())
        .map_err(|error| error.message())
}

// Never send a credential to GitHub.com when a network origin is unknown or points elsewhere.
fn needs_api_url(
    origin_url: Option<&str>,
    origin: Option<&(String, String)>,
    api: Option<&str>,
) -> bool {
    api.is_none()
        && match origin {
            Some((host, _)) => host != "github.com",
            None => origin_url.is_some_and(network_origin),
        }
}

fn network_origin(url: &str) -> bool {
    if url.contains("://") || url.contains('@') {
        return true;
    }
    // Git treats a colon before any slash as an SCP-style remote. On Windows,
    // preserve drive-qualified local paths instead.
    if cfg!(windows)
        && url.as_bytes().get(1) == Some(&b':')
        && url.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
    {
        return false;
    }
    url.find(':')
        .is_some_and(|colon| url.find('/').is_none_or(|slash| colon < slash))
}

fn origin_parts(url: &str) -> Option<(String, String)> {
    let (authority, path) = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("ssh://"))
    {
        rest.split_once('/')?
    } else {
        network_origin(url).then_some(())?;
        let (authority, path) = url.split_once(':')?;
        if authority.contains('/') {
            return None;
        }
        (authority, path)
    };
    let authority = if let Some((user, host)) = authority.split_once('@') {
        valid_origin_user(user).then_some(())?;
        host
    } else {
        authority
    };
    let host = hostname(authority)?;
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
    .then(|| (host, path.into()))
}

fn valid_origin_user(user: &str) -> bool {
    !user.is_empty()
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

fn hostname(authority: &str) -> Option<String> {
    if let Some(rest) = authority.strip_prefix("[::1]") {
        return (rest.is_empty()
            || rest.strip_prefix(':').is_some_and(|port| {
                !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
            }))
        .then(|| "::1".into());
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) if !port.is_empty() => (host, port),
        Some(_) => return None,
        None => (authority, ""),
    };
    if host.is_empty()
        || (!port.is_empty() && !port.bytes().all(|b| b.is_ascii_digit()))
        || host.split('.').any(|part| {
            part.is_empty()
                || part.starts_with('-')
                || part.ends_with('-')
                || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

fn token_host(origin: Option<&str>, api: Option<&str>) -> Option<String> {
    let Some(api) = api else {
        return Some(origin.unwrap_or("github.com").to_owned());
    };
    let (scheme, rest) = api.split_once("://")?;
    let host = hostname(rest.split('/').next()?)?;
    if scheme != "https"
        && !(scheme == "http" && ["localhost", "127.0.0.1", "::1"].contains(&host.as_str()))
    {
        return None;
    }
    Some(if host == "api.github.com" {
        "github.com".into()
    } else {
        host
    })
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
        instruction: "Explain the change and its checks in an inline description. Run `gh pr create --head <branch> --title \"…\" --body \"<description>\"`, using the run's branch. For an empty description, run `gh pr edit N --body \"<description>\"`. Pass the description inline; this step may write no file and cannot use heredocs. Never write a CI-skip marker; describe it in words instead. Keep the head at the certified commit. Do not merge. Call done so the core can check the open pull request. Keep any existing title or description unless it has a marker; ask the owner before changing either for any other reason. If the owner wrote text with a marker, ask before editing it.",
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

fn config_refusal(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "config",
        error.to_string(),
        "Fix .adlc/config.json, then retry.",
    )
}

pub(crate) fn repository_skip_tokens(config: &Value) -> Result<Vec<String>, Refusal> {
    adlc_paths::config::pull_request_skip_tokens(config).map_err(config_refusal)
}

fn configured_skip_tokens(ctx: &CheckCtx, state: &Value) -> Result<Vec<String>, Refusal> {
    use crate::signals;
    let saved = serde_json::from_value::<Option<state::SignalBase>>(state["signal_base"].clone())
        .map_err(|_| host_error("Restore the run's base in state.json, then call done."))?;
    let base = if saved.is_none()
        && !ctx
            .state_dir
            .join("base")
            .try_exists()
            .map_err(config_refusal)?
    {
        None
    } else {
        signals::recorded_run_base(ctx.top, ctx.state_dir, saved.as_ref())?
    };
    let base = signals::base_config(ctx.top, base.as_deref())?;
    let working = signals::config(ctx.top)
        .map_err(|e| config_refusal(format!("Cannot read .adlc/config.json: {e}.")))?;
    let mut tokens = Vec::new();
    for text in [base.as_deref(), working.as_deref().map(str::as_bytes)]
        .into_iter()
        .flatten()
    {
        let config: Value = serde_json::from_slice(text)
            .map_err(|e| config_refusal(format!("Invalid .adlc/config.json: {e}.")))?;
        tokens.extend(repository_skip_tokens(&config)?);
    }
    Ok(tokens)
}

fn has_skip_marker(text: &str, configured: &[String]) -> bool {
    const BUILTIN: &[&str] = &[
        "[skip ci]",
        "[ci skip]",
        "[no ci]",
        "[skip actions]",
        "[actions skip]",
        "***no_ci***",
    ];
    let normalized = normalize_skip_text(text);
    BUILTIN
        .iter()
        .copied()
        .chain(configured.iter().map(String::as_str))
        .any(|token| normalized.contains(token))
        || text.split(['\r', '\n']).any(|line| {
            let line = line.trim().to_ascii_lowercase();
            line.strip_prefix("skip-checks:").map(str::trim_start) == Some("true")
        })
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
        let tokens = configured_skip_tokens(ctx, &state)?;
        let fields = match (
            has_skip_marker(&pr.title, &tokens),
            has_skip_marker(&pr.body, &tokens),
        ) {
            (true, false) => Some(("title contains", "--title …")),
            (false, true) => Some(("description contains", "--body …")),
            (true, true) => Some(("title and description contain", "--title … --body …")),
            (false, false) => None,
        };
        if let Some((fields, flags)) = fields {
            return Ok(not_ready(
                format!("The pull request {fields} a skip-CI marker."),
                format!(
                    "Ask the owner first if the owner wrote the affected text. Remove the marker and describe it in words instead. Run `gh pr edit {} {flags}` with the edited text inline, then call done.",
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
        Err(error) if error.code == "config" => Outcome::Refused(error),
        Err(error) => not_ready(error.message, error.next),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::git;
    #[test]
    fn token_host_follows_origin_and_explicit_api() {
        for origin in [
            "enterprise.example:sample/project.git",
            "git@enterprise.example:sample/project.git",
            "https://enterprise.example/sample/project.git",
            "https://person@enterprise.example/sample/project.git",
            "ssh://git@enterprise.example/sample/project.git",
        ] {
            let (host, repository) = origin_parts(origin).unwrap();
            assert_eq!(host, "enterprise.example");
            assert_eq!(repository, "sample/project");
            assert_eq!(
                token_host(Some(&host), None).as_deref(),
                Some("enterprise.example")
            );
        }
        assert_eq!(
            token_host(
                Some("enterprise.example"),
                Some("https://other.example/api/v3")
            )
            .as_deref(),
            Some("other.example")
        );
        assert_eq!(
            token_host(None, Some("https://api.github.com")).as_deref(),
            Some("github.com")
        );
        assert!(token_host(None, Some("https://user@example.com/api/v3")).is_none());
        assert!(needs_api_url(
            Some("http://enterprise.example/sample/project"),
            None,
            None
        ));
        assert!(!needs_api_url(Some("/local/project"), None, None));
        assert!(!needs_api_url(Some("./local/name:project"), None, None));
        assert!(needs_api_url(
            Some("enterprise.example:invalid"),
            None,
            None
        ));
        assert_eq!(
            repository_from_origin("github.com:sample/project.git").as_deref(),
            Some("sample/project")
        );
        assert_eq!(
            api_destination(Some("enterprise.example:sample/project.git"), None),
            Err(DestinationError::NeedsApiUrl)
        );
        assert_eq!(
            api_destination(
                Some("enterprise.example:sample/project.git"),
                Some("https://enterprise.example/api/v3".into())
            ),
            Ok((
                "https://enterprise.example/api/v3".into(),
                "enterprise.example".into()
            ))
        );
        assert!(!needs_api_url(
            Some("http://enterprise.example/sample/project"),
            None,
            Some("https://enterprise.example/api/v3")
        ));
    }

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
        server.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"main","sha":sha,"repo":{"full_name":"EXAMPLE/Project"}},"state":"open","draft":true,"merged_at":null,"title":"Change","body":"Description"}]));
        let dir = repo.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("state.json"), r#"{"branch":"main"}"#).unwrap();
        adlc_packs::changes::record_base(&repo, &dir).unwrap();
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

    fn with_pull(base_config: &str, working_config: &str, title: &str, body: &str) -> Outcome {
        with_pull_base(Some(base_config), working_config, title, body)
    }

    fn with_pull_base(
        base_config: Option<&str>,
        working_config: &str,
        title: &str,
        body: &str,
    ) -> Outcome {
        let repo = crate::testutil::temp_repo("pr-text");
        git(&repo, &["symbolic-ref", "HEAD", "refs/heads/main"]).unwrap();
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        let config_path = repo.join(".adlc/config.json");
        std::fs::write(
            &config_path,
            base_config.unwrap_or(r#"{"pullRequest":{"skipTokens":["[base marker]"]}}"#),
        )
        .unwrap();
        git(&repo, &["add", "--", ".adlc/config.json"]).unwrap();
        git(&repo, &["commit", "--no-gpg-sign", "-m", "Synthetic base"]).unwrap();
        let dir = repo.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        if base_config.is_some() {
            adlc_packs::changes::record_base(&repo, &dir).unwrap();
        }
        std::fs::write(&config_path, working_config).unwrap();
        std::fs::write(dir.join("state.json"), r#"{"branch":"main"}"#).unwrap();
        let sha = read_git(&repo, &["rev-parse", "HEAD"]).unwrap();
        let run = "T-0000000000000000000000000A";
        adlc_evidence::close_run(&adlc_evidence::CloseRun {
            repo: &repo,
            ticket: run,
            branch: Some("main"),
            signals: &[],
            signer: &adlc_evidence::Signer::Unsigned,
        });
        let server = host_fixture::Server::new();
        server.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"main","sha":sha,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"title":title,"body":body}]));
        check_with(
            &CheckCtx {
                eval: None,
                top: &repo,
                run,
                state_dir: &dir,
                answers: &[],
                on_done: true,
            },
            &host(&server),
            &Settings::default(),
        )
    }

    fn refuses_without_echoing(outcome: Outcome, marker: &str, title: bool, body: bool) {
        let Outcome::NotReady { message, next } = outcome else {
            panic!("expected a refusal for {marker}, got {outcome:?}");
        };
        assert!(message.contains("skip-CI marker"), "{message}");
        assert!(next.contains("describe it in words"), "{next}");
        assert!(
            next.contains("Ask the owner first") && next.contains("if the owner wrote"),
            "{next}"
        );
        let options = match (title, body) {
            (true, false) => "--title …",
            (false, true) => "--body …",
            (true, true) => "--title … --body …",
            _ => unreachable!(),
        };
        assert_eq!(message.contains("title"), title, "{message}");
        assert_eq!(message.contains("description"), body, "{message}");
        assert!(
            next.contains(&format!("`gh pr edit 7 {options}`")),
            "{next}"
        );
        for text in [message, next] {
            assert!(!text.to_ascii_lowercase().contains(marker), "{text}");
        }
    }

    #[test]
    fn refuses_raw_ci_skip_markers_in_title_or_description() {
        for (title, body, marker) in [
            ("Update [SKIP\t  CI]", "Synthetic change", "[skip ci]"),
            ("Update", "`[ci skip]`", "[ci skip]"),
            ("Update", "```\n[no ci]\n```", "[no ci]"),
            ("Update", "<!-- [skip actions] -->", "[skip actions]"),
            (
                "Update",
                "<details>\n[actions skip]\n</details>",
                "[actions skip]",
            ),
            ("Update", "***no_ci***", "***no_ci***"),
            (
                "Update",
                "Notes\n  SKIP-CHECKS: \t true\n",
                "skip-checks: true",
            ),
            ("Update", "Notes\nskip-checks:true", "skip-checks:true"),
            ("Update", "[skip\n  ci]", "[skip ci]"),
        ] {
            refuses_without_echoing(
                with_pull("{}", "{}", title, body),
                marker,
                title != "Update",
                title == "Update",
            );
        }
        refuses_without_echoing(
            with_pull("{}", "{}", "[skip ci]", "[skip ci]"),
            "[skip ci]",
            true,
            true,
        );
        assert_eq!(
            with_pull(
                "{}",
                "{}",
                "Update",
                "Use the skip-CI marker in words; skip-checks:true is not a line."
            ),
            Outcome::Pass
        );
    }

    #[test]
    fn unions_skip_markers_from_base_and_working_config() {
        let base = r#"{"pullRequest":{"skipTokens":["[omit  rollout]"]}}"#;
        let working = r#"{"pullRequest":{"skipTokens":["[omit publish]"]}}"#;
        for marker in ["[omit rollout]", "[omit publish]"] {
            refuses_without_echoing(
                with_pull(base, working, "Update", &marker.to_ascii_uppercase()),
                marker,
                false,
                true,
            );
        }
    }

    #[test]
    fn invalid_pull_request_config_names_the_key_and_fix() {
        for (value, key) in [
            (json!({"skipToken":[]}), "pullRequest.skipToken"),
            (json!({"skipTokens":true}), "pullRequest.skipTokens"),
            (json!({"skipTokens":["ab"]}), "pullRequest.skipTokens"),
            (json!({"skipTokens":["   "]}), "pullRequest.skipTokens"),
            (json!({"skipTokens":[" x "]}), "pullRequest.skipTokens"),
            (
                json!({"skipTokens":["x".repeat(65)]}),
                "pullRequest.skipTokens",
            ),
            (json!({"skipTokens":["one\ntwo"]}), "pullRequest.skipTokens"),
            (json!({"skipTokens":["one\ttwo"]}), "pullRequest.skipTokens"),
            (
                json!({"skipTokens":["[omit work]", "[OMIT  WORK]"]}),
                "pullRequest.skipTokens",
            ),
            (
                json!({"skipTokens":(0..21).map(|n| format!("[omit {n}]")).collect::<Vec<_>>()}),
                "pullRequest.skipTokens",
            ),
            (json!([]), "pullRequest"),
        ] {
            let invalid = json!({"pullRequest":value}).to_string();
            for (base, working) in [("{}", invalid.as_str()), (&invalid, "{}")] {
                let outcome = with_pull(base, working, "Update", "Synthetic change");
                assert!(
                    matches!(outcome, Outcome::Refused(ref refusal)
                        if refusal.code == "config" && refusal.message.contains(key)
                            && refusal.message.to_ascii_lowercase().contains("remove it")
                            && refusal.next.contains("Fix .adlc/config.json")),
                    "{outcome:?}"
                );
            }
        }
    }

    #[test]
    fn no_recorded_base_checks_working_tree_only() {
        let working = r#"{"pullRequest":{"skipTokens":["[work marker]"]}}"#;
        assert_eq!(
            with_pull_base(None, working, "Update", "[base marker]"),
            Outcome::Pass
        );
        refuses_without_echoing(
            with_pull_base(None, working, "Update", "[work marker]"),
            "[work marker]",
            false,
            true,
        );
    }

    #[test]
    fn trims_skip_tokens_before_matching_and_measuring() {
        let config = r#"{"pullRequest":{"skipTokens":["[x] "]}}"#;
        refuses_without_echoing(
            with_pull("{}", config, "[x]", "Normal text"),
            "[x]",
            true,
            false,
        );
        let padded =
            json!({"pullRequest":{"skipTokens":[format!("[x]{}", " ".repeat(64))]}}).to_string();
        assert_eq!(
            with_pull("{}", &padded, "Update", "Normal text"),
            Outcome::Pass
        );
    }

    #[test]
    fn instruction_asks_before_editing_owner_text_with_a_marker() {
        assert!(step().instruction.contains("If the owner wrote"));
    }
}
