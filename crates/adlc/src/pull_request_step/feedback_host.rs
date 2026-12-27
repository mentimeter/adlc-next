//! Raw reads of a pull request's feedback. [`crate::feedback::collect`] decides what they mean.
use super::*;

/// The most pages of 100 that one feedback list reads.
pub(crate) const FEEDBACK_PAGES: u8 = 3;

impl GitHubPullRequests {
    /// Reads whether pull request `number` is still open: its `state` is `open` and it is not
    /// merged.
    pub(crate) fn is_open(&self, number: u64) -> Result<bool, Refusal> {
        let repository = self.0.repository().to_string();
        let pull = self
            .0
            .api_call("GET", &format!("/repos/{repository}/pulls/{number}"), None)
            .map_err(|_| host_error("GitHub pull request lookup failed."))?;
        Ok(pull["state"] == "open" && pull["merged"] != true)
    }

    /// Reads the pull request, its comments and reviews, and the checks on its live head.
    /// The result is the host object that [`crate::feedback::collect`] reads.
    pub(crate) fn feedback_snapshot(&self, number: u64) -> Result<Value, Refusal> {
        let repository = self.0.repository().to_string();
        let get = |path: String| {
            self.0
                .api_call("GET", &path, None)
                .map_err(|_| host_error("GitHub feedback lookup failed."))
        };
        let pull = get(format!("/repos/{repository}/pulls/{number}"))?;
        let head = pull["head"]["sha"]
            .as_str()
            .filter(|sha| valid_commit(sha))
            .ok_or_else(|| host_error("GitHub returned an invalid pull request head."))?
            .to_string();
        let mut incomplete = Vec::new();
        let mut pages = |name: &str, path: String| -> Result<Vec<Value>, Refusal> {
            let mut all = Vec::new();
            for page in 1..=FEEDBACK_PAGES {
                let value = get(format!("{path}?per_page=100&page={page}"))?;
                let entries = value
                    .as_array()
                    .filter(|entries| entries.len() <= 100)
                    .ok_or_else(|| host_error("GitHub returned an invalid feedback list."))?;
                all.extend(entries.iter().cloned());
                if entries.len() < 100 {
                    return Ok(all);
                }
            }
            incomplete.push(json!(name));
            Ok(all)
        };
        let review_comments = pages(
            "reviewComments",
            format!("/repos/{repository}/pulls/{number}/comments"),
        )?;
        let comments = pages(
            "comments",
            format!("/repos/{repository}/issues/{number}/comments"),
        )?;
        let reviews = pages(
            "reviews",
            format!("/repos/{repository}/pulls/{number}/reviews"),
        )?;
        let mut listed = |name: &str, path: String, key: &str| -> Result<Vec<Value>, Refusal> {
            let value = get(format!("{path}?per_page=100"))?;
            let entries = value[key]
                .as_array()
                .ok_or_else(|| host_error("GitHub returned an invalid check list."))?;
            if value["total_count"]
                .as_u64()
                .is_some_and(|total| total > entries.len() as u64)
            {
                incomplete.push(json!(name));
            }
            Ok(entries.clone())
        };
        let check_runs = listed(
            "checkRuns",
            format!("/repos/{repository}/commits/{head}/check-runs"),
            "check_runs",
        )?;
        // A failing check's failure annotations make the short log excerpt. GitHub leaves the
        // job log to a zip download, so the annotations are the readable excerpt.
        let mut check_runs = check_runs;
        for run in check_runs.iter_mut() {
            let failed = run["status"] == "completed"
                && run["conclusion"].as_str().is_some_and(|conclusion| {
                    crate::feedback::FAILED_CONCLUSIONS.contains(&conclusion)
                });
            let Some(id) = run["id"].as_u64().filter(|_| failed) else {
                continue;
            };
            if let Ok(value) = get(format!(
                "/repos/{repository}/check-runs/{id}/annotations?per_page=100"
            )) && let Some(list) = value.as_array()
            {
                run["annotations"] = json!(list.iter().take(20).cloned().collect::<Vec<_>>());
            }
        }
        let statuses = listed(
            "statuses",
            format!("/repos/{repository}/commits/{head}/status"),
            "statuses",
        )?;
        Ok(json!({
            "repository": repository,
            "pullRequest": pull,
            "reviewComments": review_comments,
            "comments": comments,
            "reviews": reviews,
            "checkRuns": check_runs,
            "statuses": statuses,
            "incomplete": incomplete,
        }))
    }
}
