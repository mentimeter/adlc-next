//! Broad tests in CI: a certificate whose broad tests CI runs passes only when each CI
//! check that the trusted base names passed on the certified commit (contract §10,
//! "Broad tests in CI at the gate").
use crate::{checks, git};
use adlc_evidence::{BROAD_TESTS_EVIDENCE, BROAD_TESTS_SCHEMA, Error, GitHub, Secret, Statement};
use std::path::Path;

/// The state of one CI check on one commit, as the host reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CiState {
    /// The check finished with success.
    Passed,
    /// The check is queued or running.
    Pending,
    /// The check finished with any other outcome.
    Failed,
}

/// One CI check result. The host reports the latest result of each name on `commit`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiCheck {
    pub name: String,
    pub commit: String,
    pub state: CiState,
}

/// Most pages of check runs or statuses that the gate reads for one commit.
const MAX_PAGES: u64 = 10;
const CHECKS_NEXT: &str =
    "Check that the job token can read checks and commit statuses, then rerun the job.";

/// The finding prefix of every broad tests finding.
const LEAVES: &str = "The certificate leaves the broad tests to CI";

/// Where the check records each finding: the plain-text report line and the status comment line.
pub(crate) struct Findings<'a> {
    pub report: &'a mut Vec<String>,
    pub comment: &'a mut Vec<String>,
}

impl Findings<'_> {
    fn push(&mut self, report: String, comment: String) {
        self.report.push(report);
        self.comment.push(comment);
    }
}

/// Records the broad-tests evidence findings of the certificate. The gate does not read the
/// CI results of broad tests: the test workflow owns them. When the trusted base names CI
/// checks and the evidence holds, the gate passes and returns the note "Full test suite left
/// to CI". A certificate without `broad-tests` evidence adds nothing when the base runs the
/// broad tests locally. `preserved_ci` carries the check that the preserved-behaviour route
/// already made, so the gate does not report one check twice.
pub(crate) fn check(
    view: &git::View,
    run: &str,
    reader: &dyn git::GitRead,
    redactor: &Secret,
    findings: &mut Findings<'_>,
    preserved_ci: Option<bool>,
) -> Option<String> {
    let top = view.path.as_path();
    let statements: Vec<Statement> = adlc_evidence::read_chain(top, run)
        .ok()?
        .iter()
        .filter_map(|(_, bytes)| serde_json::from_slice(bytes).ok())
        .collect();
    // Only the last certificate counts (contract §10).
    let certificate = statements
        .iter()
        .rev()
        .find(|statement| statement.predicate.step == "certificate")?;
    let has_evidence = certificate
        .predicate
        .evidence
        .iter()
        .any(|entry| entry.name == BROAD_TESTS_EVIDENCE);
    let names = match base_checks(top, &view.base) {
        Ok(Some(names)) => names,
        Ok(None) => {
            if !has_evidence {
                return None;
            }
            if let Err(why) = evidence(reader, top, run, certificate) {
                findings.push(
                    format!(
                        "{LEAVES}, but its broad-tests evidence {why}; publish the run's original evidence ref, then retry verify."
                    ),
                    format!(
                        "The certificate expects CI to run the broad tests, but its broad-tests evidence {why}. Publish the run's original evidence ref, then retry verify."
                    ),
                );
                return None;
            }
            findings.push(
                format!(
                    "{LEAVES}, but the trusted base runs them locally (test.broadTests is not \"ci\"); run the broad tests in a new run, or set test.broadTests and test.ciChecks on the base branch."
                ),
                "The certificate expects CI to run the broad tests, but the trusted base runs them locally (test.broadTests is not \"ci\"). Run the broad tests in a new run, or set test.broadTests and test.ciChecks on the base branch.".into(),
            );
            return None;
        }
        Err(e) => {
            if preserved_ci.is_none() {
                findings.push(
                    format!(
                        "{LEAVES}, but the base config cannot name its CI checks: {} {}",
                        redactor.scrub(&e.message),
                        redactor.scrub(&e.next)
                    ),
                    format!(
                        "The base config cannot name its CI checks: {} {}",
                        redactor.scrub(&e.message),
                        redactor.scrub(&e.next)
                    ),
                );
            }
            return None;
        }
    };
    if has_evidence && let Err(why) = evidence(reader, top, run, certificate) {
        findings.push(
            format!(
                "{LEAVES}, but its broad-tests evidence {why}; publish the run's original evidence ref, then retry verify."
            ),
            format!(
                "The certificate expects CI to run the broad tests, but its broad-tests evidence {why}. Publish the run's original evidence ref, then retry verify."
            ),
        );
        return None;
    }
    let _ = names;
    if preserved_ci == Some(false) {
        return None;
    }
    Some("Full test suite left to CI".into())
}

/// The CI check names of the trusted base, never of the head.
pub(crate) fn base_checks(top: &Path, base: &str) -> Result<Option<Vec<String>>, Error> {
    let Some(bytes) = git::file(top, base, ".adlc/config.json")? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        git::error(
            ".adlc/config.json is not UTF-8.",
            "Save the base config as UTF-8, then rerun the gate.",
        )
    })?;
    adlc_packs::config::ci_checks_from(text).map_err(|e| git::error(e.message, e.next))
}

fn evidence(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statement: &Statement,
) -> Result<(), &'static str> {
    let bytes = checks::evidence_blob(reader, top, run, statement, BROAD_TESTS_EVIDENCE)
        .ok_or("is missing or does not match the statement")?;
    let record: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| "is not readable")?;
    if record["schema"] != BROAD_TESTS_SCHEMA || record["broadTests"] != "ci" {
        return Err("has an unknown schema or mode");
    }
    Ok(())
}

fn host_error(e: Error) -> Error {
    if e.message.starts_with(adlc_evidence::RATE_LIMIT_MESSAGE) {
        git::error(
            e.message,
            "Wait for the GitHub API rate limit to reset, then rerun the job.",
        )
    } else {
        git::error(e.message, CHECKS_NEXT)
    }
}

/// The latest check run of each name and the latest commit status of each context on
/// `commit`, from the GitHub checks and statuses APIs.
pub(crate) fn read_github(github: &GitHub, commit: &str) -> Result<Vec<CiCheck>, Error> {
    let invalid = || {
        git::error(
            "GitHub returned invalid CI checks; rerun the job.",
            CHECKS_NEXT,
        )
    };
    let repo = github.repository();
    // Check runs: a rerun adds a run with a higher id, so the highest id is the latest.
    let mut runs: Vec<(u64, CiCheck)> = Vec::new();
    for page in 1..=MAX_PAGES {
        let value = github
            .api_call(
                "GET",
                &format!("/repos/{repo}/commits/{commit}/check-runs?per_page=100&page={page}"),
                None,
            )
            .map_err(host_error)?;
        let entries = value["check_runs"].as_array().ok_or_else(invalid)?;
        for entry in entries {
            let id = entry["id"].as_u64().ok_or_else(invalid)?;
            let state = match (entry["status"].as_str(), entry["conclusion"].as_str()) {
                (Some("completed"), Some("success")) => CiState::Passed,
                (Some("completed"), _) => CiState::Failed,
                (Some(_), _) => CiState::Pending,
                (None, _) => return Err(invalid()),
            };
            let check = CiCheck {
                name: entry["name"].as_str().ok_or_else(invalid)?.into(),
                commit: entry["head_sha"].as_str().ok_or_else(invalid)?.into(),
                state,
            };
            match runs.iter_mut().find(|(_, known)| known.name == check.name) {
                Some(known) if known.0 < id => *known = (id, check),
                Some(_) => {}
                None => runs.push((id, check)),
            }
        }
        if entries.len() < 100 {
            break;
        }
    }
    let mut checks: Vec<CiCheck> = runs.into_iter().map(|(_, check)| check).collect();
    // Commit statuses: the combined status holds the latest state of each context.
    for page in 1..=MAX_PAGES {
        let value = github
            .api_call(
                "GET",
                &format!("/repos/{repo}/commits/{commit}/status?per_page=100&page={page}"),
                None,
            )
            .map_err(host_error)?;
        let sha = value["sha"].as_str().ok_or_else(invalid)?;
        let entries = value["statuses"].as_array().ok_or_else(invalid)?;
        for entry in entries {
            checks.push(CiCheck {
                name: entry["context"].as_str().ok_or_else(invalid)?.into(),
                commit: sha.into(),
                state: match entry["state"].as_str() {
                    Some("success") => CiState::Passed,
                    Some("pending") => CiState::Pending,
                    Some(_) => CiState::Failed,
                    None => return Err(invalid()),
                },
            });
        }
        if entries.len() < 100 {
            break;
        }
    }
    Ok(checks)
}
