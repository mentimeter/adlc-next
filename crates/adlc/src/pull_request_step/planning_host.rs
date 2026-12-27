//! Strict metadata reads for the one-time planning snapshot.
use super::*;

impl GitHubPullRequests {
    pub fn for_retroactive(top: &Path) -> Result<Self, &'static str> {
        let destination = resolve_destination(top, std::env::var("GITHUB_REPOSITORY").ok(), false)
            .map_err(|error| match error {
                DestinationError::MissingOrigin | DestinationError::NeedsBinding => {
                    "no-github-origin"
                }
                DestinationError::ReadFailed
                | DestinationError::InvalidApiUrl
                | DestinationError::InvalidRepository => "host-error",
            })?;
        let token = crate::github_token::lookup(&destination.host, top).map_err(|_| "no-token")?;
        GitHub::new(destination.api, destination.repository, token)
            .map(Self)
            .map_err(|_| "host-error")
    }
    pub fn repository(&self) -> &str {
        self.0.repository()
    }

    /// Read open pull requests for a branch, even when its local head is not pushed.
    pub(crate) fn planning_branch(&self, branch: &str) -> Result<Vec<Value>, Refusal> {
        let owner = self.0.repository().split('/').next().unwrap_or_default();
        let head = format!("{owner}:{branch}");
        let encoded: String = head
            .bytes()
            .map(|byte| {
                if byte.is_ascii_alphanumeric() || b"-_.".contains(&byte) {
                    (byte as char).to_string()
                } else {
                    format!("%{byte:02X}")
                }
            })
            .collect();
        let value = self
            .0
            .api_call(
                "GET",
                &format!(
                    "/repos/{}/pulls?state=open&head={encoded}&per_page=100",
                    self.0.repository()
                ),
                None,
            )
            .map_err(|_| host_error("GitHub pull-request lookup failed."))?;
        value
            .as_array()
            .filter(|values| values.len() < 100)
            .cloned()
            .ok_or_else(|| host_error("Invalid or incomplete pull-request list."))
    }

    pub(super) fn planning_pulls(&self, sha: &str) -> Result<Vec<Value>, Refusal> {
        if !valid_commit(sha) {
            return Err(host_error("Invalid head commit."));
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
            .map_err(|error| {
                if error.message.contains("HTTP 404;") || error.message.contains("HTTP 422;") {
                    Refusal::new(
                        "head-not-pushed",
                        "GitHub does not know the head commit.",
                        "Push the head commit before starting another run.",
                    )
                } else {
                    host_error("GitHub pull-request lookup failed.")
                }
            })?;
        let values = value
            .as_array()
            .filter(|values| values.len() < 100)
            .ok_or_else(|| host_error("Invalid or incomplete pull-request list."))?;
        values.iter().map(|value| {
            let parse = || Some(json!({
                "number":value["number"].as_u64().filter(|n| *n > 0)?,
                "url":value["html_url"].as_str()?,
                "headBranch":value["head"]["ref"].as_str()?,
                "headSha":value["head"]["sha"].as_str().filter(|sha| valid_commit(sha))?,
                "headRepo":value["head"]["repo"]["full_name"].as_str()?,
                "state":value["state"].as_str().filter(|s| ["open", "closed"].contains(s))?,
                "author":value["user"]["login"].as_str()?,
                "draft":value["draft"].as_bool()?,
                "title":value["title"].as_str()?,
                "body":match &value["body"] { Value::Null => "", Value::String(body) => body, _ => return None },
            }));
            parse().ok_or_else(|| host_error("GitHub returned invalid planning metadata."))
        }).collect()
    }
    pub(super) fn planning_reviews(&self, number: u64, page: u8) -> Result<Vec<Value>, Refusal> {
        let value = self
            .0
            .api_call(
                "GET",
                &format!(
                    "/repos/{}/pulls/{number}/reviews?per_page=100&page={page}",
                    self.0.repository()
                ),
                None,
            )
            .map_err(|error| {
                host_error(format!("GitHub review lookup failed. {}", error.message))
            })?;
        value.as_array().filter(|a| a.len() <= 100).ok_or_else(|| host_error("Invalid review list."))?.iter().map(|value| {
            let parse = || Some(json!({
                "id":value["id"].as_u64().filter(|n| *n > 0)?,
                "login":value["user"]["login"].as_str()?,
                "userType":value["user"]["type"].as_str()?,
                // The reviewer's relation to the repository, such as `MEMBER`. Absent stays null.
                "association":value["author_association"].as_str(),
                "state":value["state"].as_str().filter(|s| ["APPROVED", "CHANGES_REQUESTED", "DISMISSED", "COMMENTED", "PENDING"].contains(s))?,
                "commit":value["commit_id"].as_str().filter(|sha| valid_commit(sha))?,
                "submittedAt":match &value["submitted_at"] { Value::String(s) if s.len() == 20 && s.ends_with('Z') => s.as_str(), Value::Null if value["state"] == "PENDING" => "", _ => return None },
            }));
            parse().ok_or_else(|| host_error("GitHub returned invalid review metadata."))
        }).collect()
    }
}
