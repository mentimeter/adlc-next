//! Broad tests in CI: a certificate whose broad tests CI runs passes only when each CI
//! check that the trusted base names passed on the certified commit (contract §10,
//! "Broad tests in CI at the gate").
use crate::{checks, comment::Comments, git, report};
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

/// Adds a finding for each CI check of the trusted base that did not pass on the certified
/// commit. The trusted base decides the requirement: when it names CI checks, the gate checks
/// them whether or not the certificate has `broad-tests` evidence. Returns the report line
/// when every check passed. A certificate without `broad-tests` evidence adds nothing when the
/// base runs the broad tests locally. `preserved_ci` carries a check that the
/// preserved-behaviour route already made, so the gate does not report one check twice.
pub(crate) fn check(
    view: &git::View,
    run: &str,
    reader: &dyn git::GitRead,
    host: &dyn Comments,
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
    // The chain checks report a certificate without one change subject.
    let [change] = certificate.subject.as_slice() else {
        return None;
    };
    let commit = change.digest.git_commit.as_str();
    let shown = report::name(commit);
    let listed = names
        .iter()
        .map(|name| report::name(&redactor.scrub(name)))
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(passed) = preserved_ci {
        if !passed {
            return None;
        }
        return Some(format!(
            "Broad tests: the CI checks {listed} passed on the certified commit {shown}."
        ));
    }
    let reported = match full_sha(commit) {
        true => host.ci_checks(commit),
        false => return None,
    };
    let reported = match reported {
        Ok(reported) => reported,
        Err(e) => {
            findings.push(
                format!(
                    "{LEAVES}, but the gate cannot read the CI checks {listed} on the certified commit {shown}: {}. {}",
                    redactor.scrub(e.message.trim_end_matches('.')),
                    redactor.scrub(&e.next)
                ),
                format!(
                    "The gate cannot read the CI checks {listed} on the certified commit: {}. {}",
                    redactor.scrub(e.message.trim_end_matches('.')),
                    redactor.scrub(&e.next)
                ),
            );
            return None;
        }
    };
    let before = findings.report.len();
    for name in &names {
        let states: Vec<&CiState> = reported
            .iter()
            .filter(|check| check.name == *name && check.commit == commit)
            .map(|check| &check.state)
            .collect();
        let check = report::name(&redactor.scrub(name));
        if states.is_empty() {
            findings.push(
                format!(
                    "{LEAVES}, but the CI check {check} did not run on the certified commit {shown}; run it on that commit, then rerun the gate."
                ),
                format!(
                    "The CI check {check} did not run on the certified commit. Run it on that commit, then rerun the gate."
                ),
            );
        } else if states.contains(&&CiState::Failed) {
            findings.push(
                format!(
                    "{LEAVES}, but the CI check {check} failed on the certified commit {shown}; fix the broad tests in a new run, then certify again."
                ),
                format!(
                    "The CI check {check} failed on the certified commit. Fix the broad tests in a new run, then certify again."
                ),
            );
        } else if states.contains(&&CiState::Pending) {
            findings.push(
                format!(
                    "{LEAVES}, but the CI check {check} has not finished on the certified commit {shown}; wait for it to finish, then rerun the gate."
                ),
                format!(
                    "The CI check {check} has not finished on the certified commit. Wait for it to finish, then rerun the gate."
                ),
            );
        }
    }
    (findings.report.len() == before).then(|| {
        format!("Broad tests: the CI checks {listed} passed on the certified commit {shown}.")
    })
}

fn full_sha(commit: &str) -> bool {
    matches!(commit.len(), 40 | 64)
        && commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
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
