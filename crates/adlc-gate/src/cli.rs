//! CLI adapter; verification itself has no environment or model dependency.
use crate::{Comments, GitHubComments, Input, Mode, git::FetchingGit};
use adlc_evidence::{Error, GitHub, HostVerification, HostVerifier, Secret};

struct Client {
    api: String,
    repo: Option<String>,
    token: Option<String>,
}
impl Client {
    fn github(&self) -> Result<GitHub, Error> {
        let fail = || {
            Error {
                message: "No GitHub repository or job token configured.".into(),
                next: "Pass --repo owner/name and set GITHUB_TOKEN with contents: read and pull-requests: write, then retry.".into(),
            }
        };
        GitHub::new(
            self.api.clone(),
            self.repo.clone().ok_or_else(fail)?,
            Secret::new(self.token.clone().ok_or_else(fail)?),
        )
    }
}
impl HostVerifier for Client {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
        self.github()?.verify(sha)
    }
    fn repository(&self) -> Option<String> {
        self.repo.clone()
    }
}
impl Comments for Client {
    fn author(&self) -> Result<Option<String>, Error> {
        GitHubComments(self.github()?).author()
    }
    fn list(&self, pr: u64) -> Result<Vec<crate::Comment>, Error> {
        GitHubComments(self.github()?).list(pr)
    }
    fn create(&self, pr: u64, body: &str) -> Result<(), Error> {
        GitHubComments(self.github()?).create(pr, body)
    }
    fn edit(&self, id: u64, body: &str) -> Result<(), Error> {
        GitHubComments(self.github()?).edit(id, body)
    }
    fn commit_url(&self, commit: &str) -> Option<String> {
        GitHubComments(self.github().ok()?).commit_url(commit)
    }
    fn pull_request(&self, pr: u64) -> Result<crate::bots::PullRequest, Error> {
        GitHubComments(self.github()?).pull_request(pr)
    }
    fn created(&self, pr: u64) -> Result<String, Error> {
        GitHubComments(self.github()?).created(pr)
    }
    fn ci_checks(&self, commit: &str) -> Result<Vec<crate::CiCheck>, Error> {
        GitHubComments(self.github()?).ci_checks(commit)
    }
    fn release_tag_commit(&self, version: &str) -> Result<Option<String>, Error> {
        crate::producer::release_tag_commit(&self.github()?, version)
    }
    fn verified_committer(&self, commit: &str) -> Result<String, Error> {
        GitHubComments(self.github()?).verified_committer(commit)
    }
}
pub fn run(args: &[String]) -> Result<i32, String> {
    let mut base = None;
    let mut head = None;
    let mut pr = None;
    let mut mode = None;
    let mut allow_eval = false;
    let mut repo = std::env::var("GITHUB_REPOSITORY").ok();
    let mut remote = "origin".to_string();
    let usage = "verify needs --base REF --head REF --pr N [--repo owner/name] [--mode off|warn|enforce] [--remote origin].";
    let mut rest = args.iter();
    let mut seen = std::collections::BTreeSet::new();
    while let Some(flag) = rest.next() {
        if !seen.insert(flag) {
            return Err("Give each verify option only once.".into());
        }
        if flag == "--allow-eval" {
            allow_eval = true;
            continue;
        }
        let value = rest
            .next()
            .filter(|v| !v.is_empty() && !v.starts_with("--"))
            .ok_or(usage)?;
        match flag.as_str() {
            "--base" => base = Some(value.as_str()),
            "--head" => head = Some(value.as_str()),
            "--pr" => {
                pr = Some(
                    value
                        .parse::<u64>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("--pr needs a positive pull request number.")?,
                )
            }
            "--mode" => {
                mode = Some(match value.as_str() {
                    "off" => Mode::Off,
                    "warn" => Mode::Warn,
                    "enforce" => Mode::Enforce,
                    _ => return Err("--mode must be off, warn or enforce.".into()),
                })
            }
            "--repo" => repo = Some(value.clone()),
            "--remote" => remote = value.clone(),
            _ => {
                return Err(
                    "Unknown verify option. Use --base, --head, --pr, --repo, --mode or --remote."
                        .into(),
                );
            }
        }
    }
    let base = base.ok_or(usage)?;
    let head = head.ok_or(usage)?;
    let pr = pr.ok_or(usage)?;
    let token = std::env::var("GITHUB_TOKEN").ok();
    let redactor = Secret::new(token.clone().unwrap_or_default());
    let builders = std::env::var("ADLC_BUILDERS").ok();
    let client = Client {
        api: std::env::var("GITHUB_API_URL").unwrap_or_else(|_| "https://api.github.com".into()),
        repo,
        token: token.clone(),
    };
    let top = match std::env::current_dir() {
        Ok(top) => top,
        Err(_) => {
            eprintln!("Cannot read the current directory; run verify from the clone.");
            return Ok(1);
        }
    };
    let git = FetchingGit { top, remote, token };
    let report = crate::verify_with_eval_builders(
        Input {
            base,
            head,
            pr,
            mode,
            redactor: &redactor,
        },
        &git,
        &client,
        &client,
        allow_eval,
        builders.as_deref(),
    );
    println!("{}", redactor.scrub(&report.text));
    Ok(report.exit_code())
}
