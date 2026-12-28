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

/// The line that marks a learn workflow as unsigned by the owner's choice. The safety check
/// accepts a workflow without a signing job only with this line, at the start of a line.
pub const UNSIGNED_MARK: &str =
    "# adlc-next: unsigned by choice. No learn pull request from this workflow verifies.";

/// Whether the learn workflow signs its statements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signing {
    /// A `sign` job signs each statement with an artifact attestation. The default.
    Signed,
    /// No job signs. For a repository without artifact attestations, such as a private
    /// repository without GitHub Enterprise Cloud.
    Unsigned,
}

/// The header lines of the template that describe the signing job.
const SIGNED_HEADER: &str =
    "# Signing: a second job signs each statement with a GitHub artifact attestation, with the
# workflow's own identity and no stored key. A reviewer checks a learn pull request with
# `gh attestation verify` and `adlc-next learn verify`. Artifact attestations need a public
# repository, or GitHub Enterprise Cloud for a private one.
";
/// The header lines of an unsigned workflow. The mark follows them.
const UNSIGNED_HEADER: &str = "# Signing: none. The owner chose `adlc-next init --learn-ci --unsigned`. To sign the statements,
# remove this file and run `adlc-next init --learn-ci`.
";
/// The comment that starts the signing job, to the end of the template.
const SIGN_JOB: &str = "\n  # Signs the learn statements.";

/// The workflow text that installs `version` of adlc-next.
pub fn workflow(version: &str) -> String {
    TEMPLATE.replace(VERSION_MARK, version)
}

/// The workflow text without the signing job, with the unsigned mark.
pub fn unsigned_workflow(version: &str) -> String {
    let text = workflow(version);
    let (learn, _) = text
        .split_once(SIGN_JOB)
        .expect("the template ends with the signing job");
    let learn = learn.replacen(
        SIGNED_HEADER,
        &format!("{UNSIGNED_HEADER}{UNSIGNED_MARK}\n"),
        1,
    );
    format!("{}\n", learn.trim_end())
}

/// The workflow that this binary writes.
pub fn current_workflow() -> String {
    workflow(crate::version())
}

/// The workflow that this binary writes for a signing choice.
pub fn current_workflow_for(signing: Signing) -> String {
    match signing {
        Signing::Signed => current_workflow(),
        Signing::Unsigned => unsigned_workflow(crate::version()),
    }
}

/// Whether a workflow text holds the unsigned mark.
pub fn unsigned_by_choice(text: &str) -> bool {
    text.lines().any(|line| line.trim_end() == UNSIGNED_MARK)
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

/// The digest of the new contents of each file of a proposal: the SHA-256 of their JSON object,
/// with `null` for a deleted file.
pub fn files_digest(files: &BTreeMap<String, Option<String>>) -> String {
    adlc_evidence::sha256(json!(files).to_string().as_bytes())
}

/// The learn statement: an in-toto statement whose subject is the input digest.
pub fn statement(inputs: &Inputs) -> Value {
    let mut certificates = inputs.certificates.clone();
    certificates.sort_unstable();
    certificates.dedup();
    let digest = |value: &Value| adlc_evidence::sha256(value.to_string().as_bytes());
    let proposal = inputs
        .proposal
        .map(|(branch, files)| json!({"branch": branch, "files": files_digest(files)}));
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
            "tool": {"version": crate::version(), "build": adlc_evidence::binary_version()},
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
    /// A signing job that runs a script or an action other than the artifact download and
    /// the attestation.
    Signing,
    /// A job holds YAML that the line-based check cannot read safely (flow style, explicit
    /// keys, anchors, aliases, tags or merge keys), or a reusable workflow, `secrets`, a
    /// container or services.
    Structure,
    /// No job signs the learn statements, and the workflow lacks the unsigned mark. Or it has
    /// both the mark and a signing job.
    Unsigned,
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
            Self::Signing => "signing",
            Self::Structure => "structure",
            Self::Unsigned => "unsigned",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Trigger => "it has a trigger other than schedule and workflow_dispatch",
            Self::Permissions => {
                "its permissions are wider than permissions: {} with contents, pull-requests and issues for the learn job, and id-token and attestations for the signing job"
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
            Self::Signing => {
                "the signing job runs a script or an action other than download-artifact and attest-build-provenance"
            }
            Self::Structure => {
                "a job uses YAML the check cannot read, a reusable workflow, secrets, a container or services"
            }
            Self::Unsigned => {
                "no job signs the learn statements with an artifact attestation, and the file lacks the unsigned mark, or it has both"
            }
        }
    }
}

/// The triggers a learn workflow may have.
const TRIGGERS: &[&str] = &["schedule", "workflow_dispatch"];
/// The job permissions a learn workflow may ask for.
const SCOPES: &[&str] = &[
    "contents",
    "pull-requests",
    "issues",
    "id-token",
    "attestations",
];
/// The permissions of the signing job, and the only job that may ask for them.
const SIGNING_SCOPES: &[(&str, &str)] = &[("attestations", "write"), ("id-token", "write")];
/// The actions the signing job may use. It runs no script.
const SIGNING_ACTIONS: &[&str] = &["actions/download-artifact@", ATTEST_ACTION];
/// The action that signs the learn statements.
const ATTEST_ACTION: &str = "actions/attest-build-provenance@";

/// What the safety check reads from one job.
#[derive(Default)]
struct Job {
    timed: bool,
    /// The permission scopes and their values, sorted.
    scopes: Vec<(String, String)>,
    /// Whether a `run:` key appears anywhere in the job.
    runs: bool,
    /// The `uses:` values of the steps.
    uses: Vec<String>,
    /// Every key of the job outside scripts.
    keys: Vec<String>,
    /// A line that the line-based check cannot read safely, or a job-level key it refuses.
    unreadable: bool,
}

impl Job {
    fn signing(&self) -> bool {
        self.scopes
            .iter()
            .any(|(scope, _)| scope == "id-token" || scope == "attestations")
    }
}

/// Job keys that run code the check does not see: a reusable workflow, its secrets, a
/// container and service containers.
const JOB_KEYS_REFUSED: &[&str] = &["uses", "secrets", "container", "services"];

/// Whether a line of a job hides structure from the line-based check: a flow mapping or
/// sequence, an explicit key, an anchor, an alias, a tag or a merge key.
fn hides_structure(entry: &str) -> bool {
    let body = entry.trim_start().trim_start_matches("- ").trim_start();
    if odd_key(body) || body.starts_with(['{', '[', '?', ':', '&', '*', '!', '|', '>']) {
        return true;
    }
    let Some(name) = key(body) else {
        // A plain list item, such as a path under `path: |`, holds no structure.
        return false;
    };
    let value = value(body);
    name == "<<"
        || value.starts_with(['&', '*', '!'])
        || (value.starts_with('{') && value != "{}")
        || (value.starts_with('[') && name != "needs")
}

/// The jobs of the `jobs:` block at `at`.
fn jobs_of(lines: &[&str], at: usize) -> Vec<Job> {
    let inner = block(lines, at);
    let job_level = inner.first().map_or(0, |(level, _)| *level);
    let mut jobs: Vec<Job> = Vec::new();
    let mut in_permissions = false;
    // The level of the `run:` or block scalar key whose script lines follow.
    let mut script: Option<usize> = None;
    for (level, entry) in &inner {
        if let Some(at) = script {
            if *level > at {
                continue;
            }
            script = None;
        }
        if *level == job_level {
            // A job name is a plain key with no value.
            jobs.push(Job {
                unreadable: key(entry).is_none() || !value(entry).is_empty() || odd_key(entry),
                ..Job::default()
            });
            in_permissions = false;
            continue;
        }
        let Some(job) = jobs.last_mut() else { continue };
        if hides_structure(entry) {
            job.unreadable = true;
        }
        let name = key(entry);
        let inline = value(entry);
        // A block scalar, such as `run: |` or `path: |`, holds text, not keys.
        if inline.starts_with(['|', '>']) {
            script = Some(*level);
        }
        if *level == job_level + 2 {
            in_permissions = name == Some("permissions");
            if name == Some("timeout-minutes") {
                job.timed = !inline.is_empty();
            }
            if name.is_some_and(|name| JOB_KEYS_REFUSED.contains(&name)) {
                job.unreadable = true;
            }
        } else if in_permissions && let Some(scope) = name {
            job.scopes.push((scope.to_string(), inline.to_string()));
        }
        if let Some(name) = name {
            job.keys.push(name.to_string());
        }
        match name {
            Some("run") => job.runs = true,
            Some("uses") => job.uses.push(inline.trim_matches(['\'', '"']).to_string()),
            _ => {}
        }
    }
    for job in &mut jobs {
        job.scopes.sort();
    }
    jobs
}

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

/// Whether a mapping line has a quoted key, or a key with a backslash. YAML reads escapes in a
/// quoted key, so `"\x75ses"` is `uses`. The line-based check cannot read such a key, so it
/// refuses it.
fn odd_key(line: &str) -> bool {
    let line = line.trim_start().trim_start_matches("- ").trim_start();
    if line.starts_with(['"', '\'']) && line.contains(':') {
        return true;
    }
    line.split_once(':')
        .is_some_and(|(key, _)| key.contains('\\'))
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
    let mut in_jobs = false;
    for (at, line) in lines.iter().enumerate() {
        let body = code(line);
        if body.trim().is_empty() {
            continue;
        }
        let level = indent(body);
        if level == 0 {
            in_jobs = key(body) == Some("jobs") && !odd_key(body);
        }
        // Outside the jobs, which `jobs_of` reads, no line holds a script.
        if !in_jobs && odd_key(body) {
            return Err(Problem::Structure);
        }
        let Some(name) = key(body) else { continue };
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
                    && adlc_evidence::object_id(sha)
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
            jobs = Some(jobs_of(&lines, at));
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
    let jobs = jobs.unwrap_or_default();
    if jobs.iter().any(|job| job.unreadable) {
        return Err(Problem::Structure);
    }
    // Only a job with exactly the signing scopes may hold the OIDC token. So the job that runs
    // adlc-next and writes the pull request never can.
    let signing_scopes =
        |job: &Job| {
            job.scopes.len() == SIGNING_SCOPES.len()
                && job.scopes.iter().zip(SIGNING_SCOPES).all(
                    |((scope, level), (want, want_level))| scope == want && level == want_level,
                )
        };
    if jobs.iter().any(|job| job.signing() && !signing_scopes(job)) {
        return Err(Problem::Permissions);
    }
    let all_timed = !jobs.is_empty() && jobs.iter().all(|job| job.timed);
    if !bounded || !all_timed {
        return Err(Problem::Bounds);
    }
    let signing: Vec<&Job> = jobs.iter().filter(|job| job.signing()).collect();
    for job in &signing {
        let allowed = job.uses.iter().all(|action| {
            SIGNING_ACTIONS
                .iter()
                .any(|prefix| action.starts_with(prefix))
        });
        // The download takes no other run, repository or token, so the job signs only what
        // this run's learn job uploaded.
        let elsewhere = job
            .keys
            .iter()
            .any(|key| ["run-id", "repository", "github-token"].contains(&key.as_str()));
        if job.runs || !allowed || elsewhere {
            return Err(Problem::Signing);
        }
    }
    let signs = signing.iter().any(|job| {
        job.uses
            .iter()
            .any(|action| action.starts_with(ATTEST_ACTION))
    });
    // Without a signing job, only the owner's explicit choice passes. A file with both is
    // ambiguous, so a reviewer could not tell whether to expect a signature.
    if signs == unsigned_by_choice(text) {
        return Err(Problem::Unsigned);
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
        Ok(Ok(()))
            if unsigned_by_choice(
                &std::fs::read_to_string(top.join(WORKFLOW_PATH)).unwrap_or_default(),
            ) =>
        {
            format!("learn-ci: present ({WORKFLOW_PATH}, unsigned by choice)")
        }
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
    fn an_action_pin_must_be_a_lowercase_commit() {
        let pin = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1";
        let text = current_workflow();
        assert!(text.contains(pin));
        let upper = text.replace(
            pin,
            &pin.to_ascii_uppercase()
                .replacen("ACTIONS/CHECKOUT", "actions/checkout", 1),
        );
        assert_eq!(check(&upper), Err(Problem::Unpinned));
    }

    #[test]
    fn the_shipped_workflow_passes_its_own_check() {
        assert_eq!(check(&current_workflow()), Ok(()));
        assert!(!unsigned_by_choice(&current_workflow()));
    }

    #[test]
    fn the_unsigned_workflow_has_the_mark_and_no_signing_job() {
        let text = unsigned_workflow("1.2.3-test");
        assert_eq!(check(&text), Ok(()));
        assert!(unsigned_by_choice(&text));
        assert!(text.starts_with("# Written by"));
        assert!(text.contains(UNSIGNED_HEADER) && !text.contains(SIGNED_HEADER));
        assert!(workflow("1.2.3-test").contains(SIGNED_HEADER));
        for absent in [
            "id-token",
            "attestations",
            "attest-build-provenance",
            "\n  sign:",
        ] {
            assert!(!text.contains(absent), "{absent}");
        }
        assert!(text.ends_with("retention-days: 90\n"));
        // The mark alone does not excuse a missing job, and the two together are refused.
        let unmarked = text.replace(&format!("{UNSIGNED_MARK}\n"), "");
        assert_eq!(check(&unmarked), Err(Problem::Unsigned));
        let both = format!("{UNSIGNED_MARK}\n{}", current_workflow());
        assert_eq!(check(&both), Err(Problem::Unsigned));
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
