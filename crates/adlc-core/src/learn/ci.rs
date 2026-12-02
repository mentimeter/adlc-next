//! The client CI learn job (contract §7.1, "The learn job in CI"): the workflow that
//! `adlc-next init --learn-ci` writes, the doctor line that says whether it is there, and the
//! statement that `learn propose --statement` records over what it read.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The workflow file, from the repository root.
pub const WORKFLOW_PATH: &str = ".github/workflows/adlc-learn.yml";
/// The predicate type of a learn statement.
pub const PREDICATE_TYPE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/learn-run/v1");
/// The subject name of a learn statement.
pub const SUBJECT: &str = "learn-input";

const TEMPLATE: &str = include_str!("ci-workflow.yml");
const VERSION_MARK: &str = "@VERSION@";

/// The workflow text that installs `version` of adlc-next.
pub fn workflow(version: &str) -> String {
    TEMPLATE.replace(VERSION_MARK, version)
}

/// The workflow that this binary writes.
pub fn current_workflow() -> String {
    workflow(crate::version())
}

/// What the learn statement binds. Each field comes from the default branch commit or from
/// the window of runs; none is finding text.
pub struct Inputs<'a> {
    pub base: &'a str,
    pub days: u64,
    pub runs: usize,
    /// The ledger text of the base commit, or `None` when the base has no ledger.
    pub ledger: Option<&'a str>,
    /// The certificate commits of every run of the window.
    pub certificates: Vec<&'a str>,
    /// The runs that 2 or more distinct people approved.
    pub counted: usize,
    pub input_digest: &'a str,
    /// The branch and the new contents of each file of the proposal, or `None` without learnings.
    /// A file that the proposal deletes has no contents.
    pub proposal: Option<(&'a str, &'a BTreeMap<String, Option<String>>)>,
}

/// The learn statement: an in-toto statement whose subject is the input digest.
pub fn statement(inputs: &Inputs) -> Value {
    let mut certificates = inputs.certificates.clone();
    certificates.sort_unstable();
    certificates.dedup();
    let digest = |value: &Value| adlc_evidence::sha256(value.to_string().as_bytes());
    let proposal = inputs
        .proposal
        .map(|(branch, files)| json!({"branch": branch, "files": digest(&json!(files))}));
    json!({
        "_type": adlc_evidence::STATEMENT_TYPE,
        "subject": [{
            "name": SUBJECT,
            "digest": {"sha256": inputs.input_digest.strip_prefix("sha256:").unwrap_or(inputs.input_digest)},
        }],
        "predicateType": PREDICATE_TYPE,
        "predicate": {
            "base": inputs.base,
            "window": {"days": inputs.days, "runs": inputs.runs},
            "ledger": inputs.ledger.map(|text| adlc_evidence::sha256(text.as_bytes())),
            "evidence": digest(&json!(certificates)),
            "windowRuns": certificates.len(),
            "countedRuns": inputs.counted,
            "inputDigest": inputs.input_digest,
            "proposal": proposal,
            "tool": {"version": crate::version()},
        },
    })
}

/// The stored bytes of a statement: compact JSON and one newline.
pub fn stored(statement: &Value) -> String {
    format!("{statement}\n")
}

/// Why a learn workflow breaks a safety rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A trigger other than `schedule` and `workflow_dispatch`, such as `pull_request_target`.
    Trigger,
    /// Top-level permissions other than `{}`, or a job permission outside the learn job's needs.
    Permissions,
    /// An action that is not pinned to a full commit SHA.
    Unpinned,
    /// An expression (`${{`) inside a `run:` script.
    RunInterpolation,
    /// A secret other than the repository's `GITHUB_TOKEN`.
    Token,
    /// A credential that outlives one command: a checkout that keeps its token, or an auth
    /// header written into the git config.
    Credentials,
    /// No `concurrency` with `cancel-in-progress: false`, or a job without `timeout-minutes`.
    Bounds,
}

impl Problem {
    pub fn code(self) -> &'static str {
        match self {
            Self::Trigger => "trigger",
            Self::Permissions => "permissions",
            Self::Unpinned => "unpinned",
            Self::RunInterpolation => "run-interpolation",
            Self::Token => "token",
            Self::Credentials => "credentials",
            Self::Bounds => "bounds",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Trigger => "it has a trigger other than schedule and workflow_dispatch",
            Self::Permissions => {
                "its permissions are wider than permissions: {} with contents, pull-requests and issues for the job"
            }
            Self::Unpinned => "an action is not pinned to a full commit SHA",
            Self::RunInterpolation => "a run script holds a ${{ }} expression",
            Self::Token => "it reads a secret other than GITHUB_TOKEN",
            Self::Credentials => {
                "a credential outlives one command: a checkout keeps its token, or git config holds an auth header"
            }
            Self::Bounds => {
                "it lacks concurrency with cancel-in-progress: false, or a job lacks timeout-minutes"
            }
        }
    }
}

/// The triggers a learn workflow may have.
const TRIGGERS: &[&str] = &["schedule", "workflow_dispatch"];
/// The job permissions a learn workflow may ask for.
const SCOPES: &[&str] = &["contents", "pull-requests", "issues"];

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// A line without its comment, when the comment starts outside quotes.
fn code(line: &str) -> &str {
    let mut quote = None;
    for (at, ch) in line.char_indices() {
        match (quote, ch) {
            (None, '\'' | '"') => quote = Some(ch),
            (Some(open), _) if ch == open => quote = None,
            (None, '#') if at == 0 || line[..at].ends_with(' ') => return &line[..at],
            _ => {}
        }
    }
    line
}

/// The lines below `at` that are more indented than it, without blank and comment lines.
fn block(lines: &[&str], at: usize) -> Vec<(usize, String)> {
    let base = indent(lines[at]);
    lines[at + 1..]
        .iter()
        .take_while(|line| line.trim().is_empty() || indent(line) > base)
        .map(|line| code(line).trim_end())
        .filter(|line| !line.trim().is_empty())
        .map(|line| (indent(line), line.trim().to_string()))
        .collect()
}

/// The key of a mapping line, such as `run` of `- run: |`.
fn key(line: &str) -> Option<&str> {
    let line = line.trim_start().trim_start_matches("- ");
    let (key, _) = line.split_once(':')?;
    let key = key.trim().trim_matches(['\'', '"']);
    (!key.is_empty() && !key.contains(' ')).then_some(key)
}

fn value(line: &str) -> &str {
    line.split_once(':').map_or("", |(_, value)| value.trim())
}

/// Checks the safety rules of a learn workflow. The check reads the block layout that
/// `init --learn-ci` writes; a workflow it cannot read is refused, never passed.
pub fn check(text: &str) -> Result<(), Problem> {
    let lines: Vec<&str> = text.lines().collect();
    if text.contains("pull_request_target") {
        return Err(Problem::Trigger);
    }
    // Secrets: only the repository's own token.
    let mut rest = text;
    while let Some(at) = rest.find("secrets.") {
        let name: String = rest[at + "secrets.".len()..]
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
            .collect();
        if name != "GITHUB_TOKEN" {
            return Err(Problem::Token);
        }
        rest = &rest[at + 1..];
    }
    // An auth header goes to one git command with -c, never into the git config.
    let stored_header = lines.iter().map(|line| code(line)).any(|line| {
        let lower = line.to_ascii_lowercase();
        (lower.contains("extraheader") && !lower.contains("git -c "))
            || (lower.contains("git config") && lower.contains("credential"))
    });
    if stored_header {
        return Err(Problem::Credentials);
    }
    let mut triggers = None;
    let mut top_permissions = None;
    let mut bounded = false;
    let mut jobs = None;
    for (at, line) in lines.iter().enumerate() {
        let body = code(line);
        if body.trim().is_empty() {
            continue;
        }
        let Some(name) = key(body) else { continue };
        let level = indent(body);
        if level == 0 && name == "on" {
            let found = if value(body).is_empty() {
                let inner = block(&lines, at);
                let first = inner.first().map_or(0, |(level, _)| *level);
                inner
                    .iter()
                    .filter(|(level, _)| *level == first)
                    .map(|(_, line)| key(line).unwrap_or("").to_string())
                    .collect()
            } else {
                vec![value(body).to_string()]
            };
            triggers = Some(found);
        } else if name == "permissions" {
            if level == 0 {
                top_permissions = Some(value(body).to_string());
            } else {
                let inline = value(body);
                if !inline.is_empty() && inline != "{}" {
                    return Err(Problem::Permissions);
                }
                for (_, entry) in block(&lines, at) {
                    let scope = key(&entry).ok_or(Problem::Permissions)?;
                    if !SCOPES.contains(&scope) || !["read", "write"].contains(&value(&entry)) {
                        return Err(Problem::Permissions);
                    }
                }
            }
        } else if name == "uses" {
            let action = value(body).trim_matches(['\'', '"']);
            let pinned = action.split_once('@').is_some_and(|(path, sha)| {
                path.contains('/')
                    && !path.starts_with('.')
                    && sha.len() == 40
                    && sha.bytes().all(|b| b.is_ascii_hexdigit())
            });
            if !pinned {
                return Err(Problem::Unpinned);
            }
            if action.starts_with("actions/checkout@") {
                // The step's own lines: those indented deeper than its `- `.
                let step = if body.trim_start().starts_with("- ") {
                    level
                } else {
                    level.saturating_sub(2)
                };
                let keeps_token = !lines[at + 1..]
                    .iter()
                    .map(|next| code(next).trim_end())
                    .take_while(|next| next.trim().is_empty() || indent(next) > step)
                    .any(|next| key(next) == Some("persist-credentials") && value(next) == "false");
                if keeps_token {
                    return Err(Problem::Credentials);
                }
            }
        } else if level == 0 && name == "concurrency" {
            bounded = block(&lines, at).iter().any(|(_, entry)| {
                key(entry) == Some("cancel-in-progress") && value(entry) == "false"
            });
        } else if level == 0 && name == "jobs" {
            let inner = block(&lines, at);
            let job_level = inner.first().map_or(0, |(level, _)| *level);
            let mut timed = Vec::new();
            for (level, entry) in &inner {
                if *level == job_level {
                    timed.push(false);
                } else if *level == job_level + 2
                    && key(entry) == Some("timeout-minutes")
                    && let Some(last) = timed.last_mut()
                {
                    *last = !value(entry).is_empty();
                }
            }
            jobs = Some(timed);
        } else if name == "run" {
            let inline = value(body);
            if inline.contains("${{")
                || lines[at + 1..]
                    .iter()
                    .take_while(|next| next.trim().is_empty() || indent(next) > level)
                    .any(|next| next.contains("${{"))
            {
                return Err(Problem::RunInterpolation);
            }
        }
    }
    match triggers {
        Some(found)
            if !found.is_empty() && found.iter().all(|name| TRIGGERS.contains(&name.as_str())) => {}
        _ => return Err(Problem::Trigger),
    }
    if top_permissions.as_deref() != Some("{}") {
        return Err(Problem::Permissions);
    }
    let all_timed = jobs.is_some_and(|timed| !timed.is_empty() && timed.iter().all(|t| *t));
    if !bounded || !all_timed {
        return Err(Problem::Bounds);
    }
    Ok(())
}

/// Whether the repository holds the learn job.
pub fn present(top: &Path) -> bool {
    top.join(WORKFLOW_PATH).is_file()
}

/// The doctor line of the learn job.
pub fn doctor_line(top: &Path) -> String {
    if !present(top) {
        return format!(
            "learn-ci: absent (no {WORKFLOW_PATH}). To propose learnings every week: adlc-next init --learn-ci"
        );
    }
    match std::fs::read_to_string(top.join(WORKFLOW_PATH)).map(|text| check(&text)) {
        Ok(Ok(())) => format!("learn-ci: present ({WORKFLOW_PATH})"),
        Ok(Err(problem)) => format!(
            "learn-ci: warning: {WORKFLOW_PATH} is present, but {} ({}). Fix: remove it and run adlc-next init --learn-ci",
            problem.text(),
            problem.code()
        ),
        Err(e) => format!(
            "learn-ci: warning: cannot read {WORKFLOW_PATH}: {e}. Fix: make it a readable file"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_workflow_pins_this_version_and_keeps_no_mark() {
        let text = workflow("1.2.3-test");
        assert!(text.contains("ADLC_NEXT_VERSION: '1.2.3-test'"));
        assert!(!text.contains(VERSION_MARK));
    }

    #[test]
    fn the_shipped_workflow_passes_its_own_check() {
        assert_eq!(check(&current_workflow()), Ok(()));
    }

    #[test]
    fn the_statement_binds_the_ledger_and_the_window() {
        let files = BTreeMap::from([("a".to_string(), Some("b\n".to_string()))]);
        let base = "a".repeat(40);
        let digest = format!("sha256:{}", "c".repeat(64));
        let inputs = |certificates: Vec<&'static str>, ledger: Option<&'static str>| Inputs {
            base: &base,
            days: 60,
            runs: 50,
            ledger,
            certificates,
            counted: 1,
            input_digest: &digest,
            proposal: Some(("adlc-learn/x", &files)),
        };
        let one = statement(&inputs(vec!["2", "1"], None));
        assert_eq!(one["subject"][0]["digest"]["sha256"], "c".repeat(64));
        assert_eq!(one["predicate"]["windowRuns"], 2);
        assert_eq!(one["predicate"]["ledger"], Value::Null);
        assert_eq!(
            one,
            statement(&inputs(vec!["1", "2"], None)),
            "the order of the runs does not matter"
        );
        let with_ledger = statement(&inputs(vec!["1", "2"], Some("")));
        assert_ne!(with_ledger["predicate"]["ledger"], Value::Null);
        assert_ne!(one, statement(&inputs(vec!["1"], None)));
        assert!(stored(&one).ends_with("}\n"));
    }
}
