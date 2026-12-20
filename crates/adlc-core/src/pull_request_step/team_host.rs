//! The core opens team review on the run branch without an agent or gh.
use super::*;
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct PlanPull {
    pub number: u64,
    pub url: String,
    pub author: String,
}

pub(crate) fn team_host_error(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "plan-review-host",
        message,
        "Check the repository and set GH_TOKEN to a token that can push, comment, and open pull requests, or run `gh auth login`.",
    )
}

impl GitHubPullRequests {
    pub(crate) fn for_team_review(top: &Path) -> Result<Self, Refusal> {
        Self::connect(
            top,
            team_host_error,
            "Team review needs a token that can push, comment, and open pull requests.",
        )
    }

    /// The host of the early draft before review (contract §6, "`pull-request`: the early
    /// draft").
    pub(crate) fn for_early_draft(top: &Path) -> Result<Self, Refusal> {
        Self::connect(
            top,
            team_host_error,
            "The draft before review needs a token that can push and open pull requests.",
        )
    }

    pub(crate) fn team_login(&self) -> Result<String, Refusal> {
        self.0
            .api_call("GET", "/user", None)
            .map_err(|e| team_host_error(e.message))?["login"]
            .as_str()
            .filter(|login| !login.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| team_host_error("Cannot read the team review token's login."))
    }

    fn team_call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Refusal> {
        self.0
            .api_call(method, &format!("/repos/{}{path}", self.repository()), body)
            .map_err(|e| team_host_error(e.message))
    }

    fn parse_plan_pull(&self, value: &Value, branch: &str) -> Result<PlanPull, Refusal> {
        let parse = || {
            let number = value["number"].as_u64().filter(|n| *n > 0)?;
            let url = value["html_url"].as_str().filter(|url| {
                url.strip_prefix("https://")
                    .and_then(|rest| rest.split_once('/'))
                    .is_some_and(|(host, path)| {
                        !host.is_empty()
                            && path.eq_ignore_ascii_case(&format!(
                                "{}/pull/{number}",
                                self.repository()
                            ))
                    })
                    && url
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b":/-_.".contains(&b))
            })?;
            let author = value["user"]["login"]
                .as_str()
                .filter(|name| !name.is_empty())?;
            (value["state"] == "open"
                && value["head"]["ref"] == branch
                && value["head"]["repo"]["full_name"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(self.repository())))
            .then(|| PlanPull {
                number,
                url: url.into(),
                author: author.into(),
            })
        };
        parse().ok_or_else(|| {
            team_host_error("GitHub returned invalid team review pull request metadata.")
        })
    }

    pub(crate) fn find_plan_pull(
        &self,
        branch: &str,
        previous: Option<u64>,
    ) -> Result<Option<PlanPull>, Refusal> {
        let (owner, _) = self
            .repository()
            .split_once('/')
            .expect("validated repository");
        let mut head = format!("{owner}%3A");
        for byte in branch.bytes() {
            if byte.is_ascii_alphanumeric() || b"-_.".contains(&byte) {
                head.push(char::from(byte));
            } else {
                write!(&mut head, "%{byte:02X}").expect("write to String");
            }
        }
        let mut matching = Vec::new();
        for page in 1..=3 {
            let list = self.team_call(
                "GET",
                &format!("/pulls?state=open&head={head}&per_page=100&page={page}"),
                None,
            )?;
            let pulls = list
                .as_array()
                .filter(|list| list.len() <= 100)
                .ok_or_else(|| {
                    team_host_error("GitHub returned an invalid list of open pull requests.")
                })?;
            for pull in pulls {
                if pull["head"]["ref"] == branch
                    && pull["head"]["repo"]["full_name"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(self.repository()))
                {
                    let pull = self.parse_plan_pull(pull, branch)?;
                    if Some(pull.number) == previous {
                        return Ok(Some(pull));
                    }
                    matching.push(pull);
                }
            }
            if pulls.len() < 100 {
                return Ok(matching.into_iter().min_by_key(|pull| pull.number));
            }
        }
        Err(team_host_error(
            "GitHub returned too many open pull requests to find the plan review.",
        ))
    }

    pub(crate) fn create_plan_draft(
        &self,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<PlanPull, Refusal> {
        let pull = self.team_call(
            "POST",
            "/pulls",
            Some(&json!({
                "head":branch, "base":base, "title":title, "body":body, "draft":true,
            })),
        )?;
        self.parse_plan_pull(&pull, branch)
    }

    /// Points pull request `number` at `base`, as `restack` does after the parent merged.
    pub(crate) fn retarget(&self, number: u64, base: &str) -> Result<(), Refusal> {
        self.team_call(
            "PATCH",
            &format!("/pulls/{number}"),
            Some(&json!({"base": base})),
        )?;
        Ok(())
    }

    pub(crate) fn post_plan_comment(&self, number: u64, body: &str) -> Result<(), Refusal> {
        self.team_call(
            "POST",
            &format!("/issues/{number}/comments"),
            Some(&json!({"body":body})),
        )?;
        Ok(())
    }

    pub(crate) fn request_plan_reviewers(
        &self,
        number: u64,
        reviewers: &[String],
    ) -> Result<(), Refusal> {
        if !reviewers.is_empty() {
            self.team_call(
                "POST",
                &format!("/pulls/{number}/requested_reviewers"),
                Some(&json!({"reviewers":reviewers})),
            )?;
        }
        Ok(())
    }
}
