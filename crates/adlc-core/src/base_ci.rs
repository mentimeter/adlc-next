//! Required-CI evidence for the exact run base commit (contract §6, "Required CI on the run base").
//!
//! At `start`, the core may read GitHub check runs and commit statuses for the exact run base
//! commit, when a GitHub origin and read token are available. The snapshot goes to `base-ci.json`
//! in the run folder. When remote CI is unavailable or offline, `start` still succeeds and records
//! the unavailability when a GitHub origin is configured.
//!
//! Only results for the exact run base commit count. An unrelated open issue or a result for
//! another commit is never proof that this base fails. The record only informs: it makes no check
//! pass, skips none, and the gate does not read it.

use crate::feedback::{FAILED_CONCLUSIONS, FAILED_STATUSES};
use crate::git::Repo;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// The record's file name in a run folder.
pub const FILE: &str = "base-ci.json";
const SCHEMA: &str = "adlc.base-ci/1";
const SOURCE: &str = "github-ci";
const CHECKS_LIMIT: usize = 64;
const TESTS_LIMIT: usize = 200;
const REASON_LIMIT: usize = 300;

/// Which list of checks defined the required-CI scope for the base commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CiScope {
    /// `test.ciChecks` in `.adlc/config.json` at the run base.
    Configured,
    /// Required status checks of the default branch on GitHub.
    BranchProtection,
    /// Test jobs detected from `.github/workflows/*.yml`.
    WorkflowTests,
}

impl CiScope {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Configured => "configured `test.ciChecks`",
            Self::BranchProtection => "branch-protection required checks",
            Self::WorkflowTests => "workflow test jobs",
        }
    }
}

/// Overall state of the required CI checks on the exact run base commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CiStatus {
    Failed,
    Passed,
    Incomplete,
    Unavailable,
}

/// One required CI check's latest result on the exact run base commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaseCiCheck {
    pub name: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Failed test names explicitly printed on failed-test lines in the check's output, if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_tests: Vec<String>,
}

/// Exact-base required-CI snapshot saved in `<run_dir>/base-ci.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaseCi {
    pub schema: String,
    pub commit: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub scope: CiScope,
    pub status: CiStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<BaseCiCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn plain(text: &str, most: usize) -> bool {
    !text.is_empty()
        && text.len() <= most
        && !text.contains('`')
        && !text.chars().any(char::is_control)
}

fn safe_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    ((trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        && trimmed.len() <= 512
        && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then(|| trimmed.to_string())
}

fn scrubbed_reason(reason: &str) -> String {
    let cleaned = adlc_evidence::scrub(reason.trim(), &[])
        .replace('`', "'")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let mut end = cleaned.len().min(REASON_LIMIT);
    while !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    cleaned[..end].trim().to_string()
}

fn backticked(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl BaseCi {
    pub(crate) fn short_commit(&self) -> &str {
        &self.commit[..self.commit.len().min(12)]
    }

    pub(crate) fn failed_checks(&self) -> Vec<&BaseCiCheck> {
        self.checks
            .iter()
            .filter(|check| {
                check.conclusion.as_deref().is_some_and(|c| {
                    FAILED_CONCLUSIONS.contains(&c) || FAILED_STATUSES.contains(&c)
                })
            })
            .collect()
    }

    pub(crate) fn all_failed_tests(&self) -> Vec<String> {
        let mut names = Vec::new();
        for check in self.failed_checks() {
            for test in &check.failed_tests {
                if !names.contains(test) {
                    names.push(test.clone());
                }
            }
        }
        names
    }

    fn valid(&self) -> bool {
        self.schema == SCHEMA
            && self.source == SOURCE
            && adlc_evidence::object_id(&self.commit)
            && self
                .repository
                .as_deref()
                .is_none_or(|repo| plain(repo, 200))
            && self.required.len() <= CHECKS_LIMIT
            && self.required.iter().all(|name| plain(name, 200))
            && self.checks.len() <= CHECKS_LIMIT
            && self.checks.iter().all(|check| {
                plain(&check.name, 200)
                    && plain(&check.status, 64)
                    && check.conclusion.as_deref().is_none_or(|c| plain(c, 64))
                    && check.url.as_deref().is_none_or(|u| safe_url(u).is_some())
                    && check.failed_tests.len() <= TESTS_LIMIT
                    && check.failed_tests.iter().all(|t| plain(t, 512))
            })
            && self
                .reason
                .as_deref()
                .is_none_or(|reason| plain(reason, REASON_LIMIT))
    }
}

/// Reads and validates `<run_dir>/base-ci.json`, when present.
pub(crate) fn for_run(run_dir: &Path) -> Option<BaseCi> {
    let bytes = std::fs::read(run_dir.join(FILE)).ok()?;
    let record: BaseCi = serde_json::from_slice(&bytes).ok()?;
    record.valid().then_some(record)
}

/// Evaluates raw GitHub check runs and commit statuses for the exact commit `commit` against
/// `required` check names. Only checks matching `required` count.
pub(crate) fn evaluate_commit_checks(
    commit: &str,
    repository: Option<String>,
    scope: CiScope,
    required: Vec<String>,
    check_runs: &[Value],
    statuses: &[Value],
) -> BaseCi {
    let mut latest_runs: BTreeMap<&str, (u64, &Value)> = BTreeMap::new();
    for run in check_runs {
        let Some(name) = run["name"].as_str() else {
            continue;
        };
        let id = run["id"].as_u64().unwrap_or(0);
        if latest_runs.get(name).is_none_or(|(seen, _)| id >= *seen) {
            latest_runs.insert(name, (id, run));
        }
    }
    let mut latest_statuses: BTreeMap<&str, (u64, &Value)> = BTreeMap::new();
    for status in statuses {
        let Some(context) = status["context"].as_str() else {
            continue;
        };
        let id = status["id"].as_u64().unwrap_or(0);
        if latest_statuses
            .get(context)
            .is_none_or(|(seen, _)| id >= *seen)
        {
            latest_statuses.insert(context, (id, status));
        }
    }

    let mut checks = Vec::new();
    let mut any_failed = false;
    let mut all_passed = !required.is_empty();
    for name in &required {
        if let Some((_, run)) = latest_runs.get(name.as_str()) {
            let status = run["status"].as_str().unwrap_or("unknown").to_string();
            let conclusion = run["conclusion"].as_str().map(str::to_string);
            let url = run["html_url"].as_str().and_then(safe_url);
            let failed = status == "completed"
                && conclusion
                    .as_deref()
                    .is_some_and(|c| FAILED_CONCLUSIONS.contains(&c));
            let passed = status == "completed" && conclusion.as_deref() == Some("success");
            let mut failed_tests = Vec::new();
            if failed {
                any_failed = true;
                let mut combined = String::new();
                if let Some(title) = run["output"]["title"].as_str() {
                    combined.push_str(title);
                    combined.push('\n');
                }
                if let Some(summary) = run["output"]["summary"].as_str() {
                    combined.push_str(summary);
                }
                for test in adlc_packs::failed_tests::names(&combined) {
                    if plain(&test, 512)
                        && !failed_tests.contains(&test)
                        && failed_tests.len() < TESTS_LIMIT
                    {
                        failed_tests.push(test);
                    }
                }
            }
            if !passed {
                all_passed = false;
            }
            checks.push(BaseCiCheck {
                name: name.clone(),
                status,
                conclusion,
                url,
                failed_tests,
            });
        } else if let Some((_, status)) = latest_statuses.get(name.as_str()) {
            let state = status["state"].as_str().unwrap_or("pending").to_string();
            let url = status["target_url"].as_str().and_then(safe_url);
            let failed = FAILED_STATUSES.contains(&state.as_str());
            let passed = state == "success";
            if failed {
                any_failed = true;
            }
            if !passed {
                all_passed = false;
            }
            let mut failed_tests = Vec::new();
            if failed && let Some(description) = status["description"].as_str() {
                for test in adlc_packs::failed_tests::names(description) {
                    if plain(&test, 512)
                        && !failed_tests.contains(&test)
                        && failed_tests.len() < TESTS_LIMIT
                    {
                        failed_tests.push(test);
                    }
                }
            }
            checks.push(BaseCiCheck {
                name: name.clone(),
                status: if failed || passed {
                    "completed".into()
                } else {
                    state.clone()
                },
                conclusion: Some(state),
                url,
                failed_tests,
            });
        } else {
            all_passed = false;
        }
    }

    let status = if any_failed {
        CiStatus::Failed
    } else if all_passed {
        CiStatus::Passed
    } else {
        CiStatus::Incomplete
    };

    BaseCi {
        schema: SCHEMA.into(),
        commit: commit.to_string(),
        source: SOURCE.into(),
        repository,
        scope,
        status,
        required,
        checks,
        reason: None,
    }
}

/// The `start` notice when required CI on the exact run base commit failed.
/// Names the source (GitHub CI and exact base commit) and scope (required checks).
pub(crate) fn start_notice(record: &BaseCi) -> Option<String> {
    if record.status != CiStatus::Failed {
        return None;
    }
    let failed = record.failed_checks();
    if failed.is_empty() {
        return None;
    }
    let names: Vec<String> = failed.iter().map(|c| c.name.clone()).collect();
    let repo_part = record
        .repository
        .as_deref()
        .map_or_else(String::new, |r| format!(" in `{r}`"));
    let tests = record.all_failed_tests();
    let tests_part = if tests.is_empty() {
        " The CI check result does not name individual failed tests.".to_string()
    } else {
        let shown = &tests[..tests.len().min(10)];
        let more = match tests.len().saturating_sub(10) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        format!(
            " Its check summary names failed tests {}{more}.",
            backticked(shown)
        )
    };
    let link_part = failed
        .iter()
        .find_map(|c| c.url.as_deref())
        .map_or_else(String::new, |url| format!(" Check: {url}."));
    Some(format!(
        "Required CI on this run's exact base commit (`{}`{repo_part}, scope: {}) failed in {}.{} {link_part} Tell the owner now, before build work: this CI result is diagnostic and skips no build check. Fixing the base branch first, or moving onto a newer base once fixed, saves the run.",
        record.short_commit(),
        record.scope.label(),
        backticked(&names),
        tests_part,
    ).replace("  ", " "))
}

/// At `start`: queries GitHub CI for the exact run base commit when available, writes
/// `base-ci.json` into `run_dir`, and returns a start notice if required CI failed there.
/// Never fails or blocks `start` when offline or when remote CI is unavailable.
///
/// Skips eval runs, retroactive runs (which verify the base directly in `base-proof` and keep
/// strict GitHub planning request sequences), and repositories with neither `test.ciChecks`
/// nor `.github/workflows/` test jobs so unconfigured checkouts make no network or credential
/// calls.
pub(crate) fn adopt(repo: &Repo, run_dir: &Path, eval: bool, retroactive: bool) -> Option<String> {
    let _ = std::fs::remove_file(run_dir.join(FILE));
    let under_test = std::env::var_os("ADLC_NEXT_REPOS").is_some_and(|p| p.is_empty())
        || std::env::var_os("CARGO_MANIFEST_DIR").is_some();
    let explicit_api = std::env::var_os("GITHUB_API_URL").is_some_and(|u| !u.is_empty());
    if eval || retroactive || (under_test && !explicit_api) {
        return None;
    }
    let base = adlc_packs::changes::base(run_dir).ok()?;
    if !adlc_evidence::object_id(&base) {
        return None;
    }
    // Check whether a GitHub destination exists before attempting any network or token read.
    if !explicit_api && !crate::pull_request_step::has_github_origin(&repo.top) {
        return None;
    }
    let configured = adlc_packs::config::ci_checks(&repo.top, adlc_packs::config::At::Run(run_dir))
        .ok()
        .flatten()
        .filter(|list| !list.is_empty());
    let workflow_checks = if configured.is_some() {
        None
    } else {
        let cmd = adlc_packs::config::test_command(&repo.top, adlc_packs::config::At::Run(run_dir))
            .ok()
            .flatten();
        let found = crate::ci_tests::detect(&repo.top, cmd.as_deref());
        (!found.checks.is_empty()).then_some(found.checks)
    };
    // Require local CI evidence scope (`test.ciChecks` or detected workflow test jobs) before
    // looking up credentials or calling GitHub, so unconfigured repositories stay offline.
    if configured.is_none() && workflow_checks.is_none() {
        return None;
    }

    let github = match crate::pull_request_step::github_for(&repo.top, |msg| {
        crate::refusal::Refusal::new("host", msg, "")
    }) {
        Ok(client) => client,
        Err(refusal) => {
            let (scope, required) = if let Some(list) = configured {
                (CiScope::Configured, list)
            } else {
                (CiScope::WorkflowTests, workflow_checks.unwrap_or_default())
            };
            let unavailable = BaseCi {
                schema: SCHEMA.into(),
                commit: base,
                source: SOURCE.into(),
                repository: crate::pull_request_step::origin_repository(&repo.top),
                scope,
                status: CiStatus::Unavailable,
                required,
                checks: Vec::new(),
                reason: Some(scrubbed_reason(&refusal.message)),
            };
            let _ = std::fs::write(
                run_dir.join(FILE),
                serde_json::to_string(&unavailable).unwrap_or_default(),
            );
            return None;
        }
    };

    let repository = github.repository().to_string();
    let (scope, required) = if let Some(list) = configured {
        (CiScope::Configured, list)
    } else if let Some(list) = branch_protection_checks(&repo.top, &github, &repository) {
        (CiScope::BranchProtection, list)
    } else {
        (CiScope::WorkflowTests, workflow_checks?)
    };

    let check_runs_result = github.api_call(
        "GET",
        &format!("/repos/{repository}/commits/{base}/check-runs?per_page=100"),
        None,
    );
    let statuses_result = github.api_call(
        "GET",
        &format!("/repos/{repository}/commits/{base}/status?per_page=100"),
        None,
    );
    let (check_runs, statuses) = match (check_runs_result, statuses_result) {
        (Err(error), Err(_)) => {
            let unavailable = BaseCi {
                schema: SCHEMA.into(),
                commit: base,
                source: SOURCE.into(),
                repository: Some(repository),
                scope,
                status: CiStatus::Unavailable,
                required,
                checks: Vec::new(),
                reason: Some(scrubbed_reason(&error.message)),
            };
            let _ = std::fs::write(
                run_dir.join(FILE),
                serde_json::to_string(&unavailable).unwrap_or_default(),
            );
            return None;
        }
        (runs, statuses) => (
            runs.ok()
                .and_then(|v| v["check_runs"].as_array().cloned())
                .unwrap_or_default(),
            statuses
                .ok()
                .and_then(|v| v["statuses"].as_array().cloned())
                .unwrap_or_default(),
        ),
    };

    let record = evaluate_commit_checks(
        &base,
        Some(repository),
        scope,
        required,
        &check_runs,
        &statuses,
    );
    if !record.valid() {
        return None;
    }
    let _ = std::fs::write(
        run_dir.join(FILE),
        serde_json::to_string(&record).unwrap_or_default(),
    );
    start_notice(&record)
}

/// Best-effort read of GitHub branch-protection required status check names for origin's default
/// branch. Returns `None` on 403/404 or missing default branch.
fn branch_protection_checks(
    top: &Path,
    github: &adlc_evidence::GitHub,
    repository: &str,
) -> Option<Vec<String>> {
    let branch = adlc_evidence::origin_head_branch(top).ok()??;
    let branch = branch.as_str();
    if branch == "HEAD" || !plain(branch, 128) || branch.contains('/') {
        return None;
    }
    let value = github
        .api_call(
            "GET",
            &format!(
                "/repos/{repository}/branches/{branch}/protection/required_status_checks/contexts"
            ),
            None,
        )
        .ok()?;
    let items: Vec<String> = value
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str().filter(|s| plain(s, 200)).map(str::to_string))
        .take(CHECKS_LIMIT)
        .collect();
    (!items.is_empty()).then_some(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BASE: &str = "1111111111111111111111111111111111111111";

    #[test]
    fn evaluates_required_ci_for_exact_base_and_ignores_unrelated_checks() {
        let failed = evaluate_commit_checks(
            BASE,
            Some("acme/app".into()),
            CiScope::Configured,
            vec!["rust (ubuntu-latest)".into(), "secret-scan".into()],
            &[
                json!({"id":1,"name":"rust (ubuntu-latest)","status":"completed","conclusion":"failure","html_url":"https://github.com/acme/app/runs/1","output":{"title":"1 test failed","summary":"test api::get ... FAILED"}}),
                json!({"id":2,"name":"secret-scan","status":"completed","conclusion":"success"}),
                json!({"id":3,"name":"rust (windows-latest)","status":"completed","conclusion":"failure"}),
            ],
            &[],
        );
        assert_eq!(failed.status, CiStatus::Failed);
        assert_eq!(failed.all_failed_tests(), ["api::get"]);
        let notice = start_notice(&failed).expect("failed required CI gives start notice");
        assert!(notice.contains("111111111111"), "{notice}");
        assert!(notice.contains("`rust (ubuntu-latest)`"), "{notice}");
        assert!(notice.contains("`api::get`"), "{notice}");
        assert!(notice.contains("configured `test.ciChecks`"), "{notice}");
        assert!(!notice.contains("windows-latest"), "{notice}");

        // An unrelated non-required failing check does not mark the base failed.
        let passed = evaluate_commit_checks(
            BASE,
            Some("acme/app".into()),
            CiScope::Configured,
            vec!["rust (ubuntu-latest)".into()],
            &[
                json!({"id":10,"name":"rust (ubuntu-latest)","status":"completed","conclusion":"success"}),
                json!({"id":11,"name":"optional-job","status":"completed","conclusion":"failure"}),
            ],
            &[],
        );
        assert_eq!(passed.status, CiStatus::Passed);
        assert_eq!(start_notice(&passed), None);

        // Pending required check is incomplete, not failed and not passed.
        let incomplete = evaluate_commit_checks(
            BASE,
            Some("acme/app".into()),
            CiScope::WorkflowTests,
            vec!["rust (ubuntu-latest)".into()],
            &[
                json!({"id":12,"name":"rust (ubuntu-latest)","status":"in_progress","conclusion":null}),
            ],
            &[],
        );
        assert_eq!(incomplete.status, CiStatus::Incomplete);
        assert_eq!(start_notice(&incomplete), None);
    }
}
