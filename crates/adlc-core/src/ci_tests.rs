//! Find the GitHub Actions checks that run the tests on each pull request (contract §11.1,
//! "Detect broad tests in CI"). `init` writes them as `test.ciChecks`; `doctor` compares them with
//! the config.
//!
//! The reader never guesses. It reads only the block YAML of usual workflows. A file, a job or a
//! check name that it cannot read exactly does not count, and the result says why.
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// The workflow folder, from the repository root.
const WORKFLOWS: &str = ".github/workflows";

/// Most CI checks that `test.ciChecks` can name.
const MOST_CHECKS: usize = 16;

/// Commands that run tests. A run script that holds one of these word sequences runs the tests.
const RUNNERS: &[&[&str]] = &[
    &["cargo", "test"],
    &["cargo", "nextest"],
    &["vitest"],
    &["jest"],
    &["npm", "test"],
    &["npm", "run", "test"],
    &["pnpm", "test"],
    &["pnpm", "run", "test"],
    &["yarn", "test"],
    &["yarn", "run", "test"],
    &["bun", "test"],
    &["bun", "run", "test"],
    &["turbo", "run", "test"],
    &["turbo", "test"],
];

/// What the workflows say about the tests in CI.
#[derive(Debug, Default, PartialEq)]
pub struct Found {
    /// The check names of the jobs that run the tests on each pull request, in file and job
    /// order. Empty when a reason in `skipped` stops them all.
    pub checks: Vec<String>,
    /// One reason for each workflow file or test job that does not count.
    pub skipped: Vec<String>,
    /// Every check name that a job of a readable workflow produces, with any trigger.
    pub produced: Vec<String>,
    /// Whether a workflow file or a check name could not be read, so `produced` can be short.
    pub partial: bool,
}

/// Reads the workflows of the repository at `top`. `command` is the test command of the
/// repository, when it has one; a run script that holds it runs the tests too.
pub fn detect(top: &Path, command: Option<&str>) -> Found {
    evaluate(&workflow_files(top), command)
}

/// Doctor's `broad-tests` lines for the repository at `top`.
pub fn doctor_lines(top: &Path) -> Vec<String> {
    let config = fs::read_to_string(top.join(".adlc/config.json")).ok();
    lines_for(config.as_deref(), |command| detect(top, command))
}

/// Doctor's lines for a config text, with `detect` for the workflows.
fn lines_for(config: Option<&str>, detect: impl FnOnce(Option<&str>) -> Found) -> Vec<String> {
    let value: Option<serde_json::Value> = config.and_then(|text| serde_json::from_str(text).ok());
    let test = value.as_ref().and_then(|value| value.get("test"));
    let command = test.and_then(|test| test["command"].as_str());
    let configured = match config.map(adlc_packs::config::ci_checks_from) {
        Some(Err(error)) => {
            return vec![format!(
                "broad-tests: warning: {} Fix: {}",
                error.message, error.next
            )];
        }
        Some(Ok(checks)) => checks,
        None => None,
    };
    let found = detect(command);
    let not_counted = found
        .skipped
        .iter()
        .map(|why| format!("broad-tests: not counted: {why}"));
    if let Some(checks) = configured {
        let stale: Vec<&String> = checks
            .iter()
            .filter(|name| !found.produced.contains(name))
            .collect();
        if stale.is_empty() {
            return vec![format!(
                "broad-tests: ok (CI runs the broad tests in {})",
                checks.join(", ")
            )];
        }
        let unread = if found.partial {
            ", and doctor could not read every workflow or check name"
        } else {
            ""
        };
        let suggestion = if found.checks.is_empty() {
            String::new()
        } else {
            format!(", such as {}", serde_json::json!(found.checks))
        };
        let mut lines = vec![format!(
            "broad-tests: warning: test.ciChecks names {}, which no workflow job produces{unread}. Fix: set test.ciChecks to the CI checks that run the tests{suggestion}, or remove test.broadTests and test.ciChecks",
            stale
                .iter()
                .map(|name| serde_json::json!(name).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )];
        lines.extend(not_counted);
        return lines;
    }
    if test.is_some_and(|test| test.get("broadTests").is_some()) {
        return vec!["broad-tests: local (set by test.broadTests)".into()];
    }
    let mut lines = vec![if found.checks.is_empty() {
        "broad-tests: local (no CI job surely runs the tests on each pull request)".to_string()
    } else {
        format!(
            "broad-tests: note: CI runs the tests on each pull request in {}. To run only the changed tests locally, add \"broadTests\": \"ci\" and \"ciChecks\": {} to test in .adlc/config.json",
            found.checks.join(", "),
            serde_json::json!(found.checks)
        )
    }];
    lines.extend(not_counted);
    lines
}

/// The workflow files under `.github/workflows`, by repository path. A file that cannot be
/// read holds the reason.
fn workflow_files(top: &Path) -> BTreeMap<String, Result<String, String>> {
    let mut files = BTreeMap::new();
    let folder = top.join(WORKFLOWS);
    if fs::symlink_metadata(&folder).is_ok_and(|meta| meta.file_type().is_symlink()) {
        files.insert(
            WORKFLOWS.to_string(),
            Err("the folder is a symlink".to_string()),
        );
        return files;
    }
    let Ok(entries) = fs::read_dir(&folder) else {
        return files;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.ends_with(".yml") || name.ends_with(".yaml")) {
            continue;
        }
        let path = format!("{WORKFLOWS}/{name}");
        let text = match entry.file_type() {
            Ok(kind) if kind.is_file() => {
                fs::read_to_string(entry.path()).map_err(|e| format!("cannot read it: {e}"))
            }
            _ => Err("it is not a regular file".to_string()),
        };
        files.insert(path, text);
    }
    files
}

/// The detection over workflow texts by repository path.
fn evaluate(files: &BTreeMap<String, Result<String, String>>, command: Option<&str>) -> Found {
    let mut found = Found::default();
    let mut parsed = BTreeMap::new();
    for (path, text) in files {
        match text.as_ref().map_err(Clone::clone).and_then(|t| parse(t)) {
            Ok(node) => {
                parsed.insert(path.clone(), node);
            }
            Err(why) => {
                found.partial = true;
                found.skipped.push(format!("{path}: {why}"));
            }
        }
    }
    let runners = runners(command);
    for (path, workflow) in &parsed {
        let triggers = Triggers::of(workflow);
        if triggers.events.iter().all(|event| event == "workflow_call")
            && !triggers.events.is_empty()
        {
            // A reusable workflow gives checks only through the jobs that call it.
            continue;
        }
        let Some(Node::Map(jobs)) = workflow.get("jobs") else {
            continue;
        };
        for (id, job) in jobs {
            let outcome = job_checks(&parsed, path, id, job, &runners);
            match &outcome.names {
                Ok(names) => found.produced.extend(names.iter().cloned()),
                Err(_) => found.partial = true,
            }
            if !outcome.tests {
                continue;
            }
            let why = triggers
                .refusal()
                .or_else(|| outcome.names.as_ref().err().cloned())
                .or_else(|| outcome.refusal.clone());
            match why {
                None => found.checks.extend(outcome.tested),
                Some(why) => found.skipped.push(format!("{path} job {id}: {why}")),
            }
        }
    }
    dedupe(&mut found.checks);
    dedupe(&mut found.produced);
    if found.checks.len() > MOST_CHECKS {
        found.skipped.push(format!(
            "{} checks run the tests, and test.ciChecks holds at most {MOST_CHECKS}",
            found.checks.len()
        ));
        found.checks.clear();
    }
    found
}

/// One `run:` step of a job that runs on pull requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestStep {
    /// The workflow file, from the repository root.
    pub file: String,
    pub job: String,
    /// The step's `name:`, or its one-based number in the job.
    pub step: String,
    /// The step's `name:`, when it has one.
    pub name: Option<String>,
    /// The `run:` script.
    pub script: String,
    /// Whether the script runs the tests, by the rules of [`detect`].
    pub runs_tests: bool,
}

/// The `run:` steps of the jobs that run on pull requests or in the merge queue, in file, job
/// and step order (contract §11.1, "Repository check proposals"). `command` is the test
/// command of the repository, when it has one. A workflow that the reader cannot read, a
/// reusable workflow and a job that calls one give no steps.
pub fn pull_request_steps(top: &Path, command: Option<&str>) -> Vec<PullRequestStep> {
    let runners = runners(command);
    let mut found = Vec::new();
    for (path, text) in workflow_files(top) {
        let Ok(workflow) = text.and_then(|text| parse(&text)) else {
            continue;
        };
        let triggers = Triggers::of(&workflow);
        if !triggers.pull_request && !triggers.merge_group {
            continue;
        }
        let Some(Node::Map(jobs)) = workflow.get("jobs") else {
            continue;
        };
        for (id, job) in jobs {
            let Some(Node::Seq(steps)) = job.get("steps") else {
                continue;
            };
            for (index, step) in steps.iter().enumerate() {
                let Some(script) = step.get("run").and_then(Node::as_str) else {
                    continue;
                };
                let name = step.get("name").and_then(Node::as_str).map(str::to_owned);
                found.push(PullRequestStep {
                    file: path.clone(),
                    job: id.clone(),
                    step: name.clone().unwrap_or_else(|| (index + 1).to_string()),
                    name,
                    script: script.to_owned(),
                    runs_tests: runs_tests(script, &runners),
                });
            }
        }
    }
    found
}

fn dedupe(names: &mut Vec<String>) {
    let mut seen = std::collections::BTreeSet::new();
    names.retain(|name| seen.insert(name.clone()));
}

/// The events of a workflow that matter here.
struct Triggers {
    pull_request: bool,
    merge_group: bool,
    /// The trigger events, for the reason when neither event is there.
    events: Vec<String>,
    /// Why the pull request trigger does not run on every pull request.
    filtered: Option<String>,
}

impl Triggers {
    fn of(workflow: &Node) -> Self {
        let mut triggers = Self {
            pull_request: false,
            merge_group: false,
            events: Vec::new(),
            filtered: None,
        };
        match workflow.get("on") {
            Some(Node::Str { text, .. }) => triggers.events.push(text.clone()),
            Some(Node::Seq(items)) => triggers
                .events
                .extend(items.iter().filter_map(Node::as_str).map(str::to_string)),
            Some(Node::Map(events)) => {
                for (event, settings) in events {
                    triggers.events.push(event.clone());
                    if event != "pull_request" {
                        continue;
                    }
                    if settings.get("paths").is_some() || settings.get("paths-ignore").is_some() {
                        triggers.filtered = Some(
                            "its pull_request trigger has a paths filter, so the check does not run on every pull request".into(),
                        );
                    } else if let Some(types) = settings.get("types")
                        && !matches!(types, Node::Seq(items) if items.iter().any(|t| t.as_str() == Some("synchronize")))
                        && types.as_str() != Some("synchronize")
                    {
                        triggers.filtered = Some(
                            "its pull_request types leave out synchronize, so the check does not run on each new commit".into(),
                        );
                    }
                }
            }
            _ => {}
        }
        triggers.pull_request = triggers.events.iter().any(|e| e == "pull_request");
        triggers.merge_group = triggers.events.iter().any(|e| e == "merge_group");
        triggers
    }

    fn refusal(&self) -> Option<String> {
        if self.pull_request {
            return self.filtered.clone();
        }
        if self.merge_group {
            return None;
        }
        Some(if self.events.is_empty() {
            "the workflow has no readable on: triggers".to_string()
        } else {
            format!(
                "the workflow runs on {} only, not on pull_request or merge_group",
                self.events.join(", ")
            )
        })
    }
}

/// What one job of a workflow gives.
struct JobOutcome {
    /// Whether a step of the job, or of the reusable workflow it calls, runs the tests.
    tests: bool,
    /// Why the job does not count, apart from its check names.
    refusal: Option<String>,
    /// Every check name of the job, or why they cannot be known.
    names: Result<Vec<String>, String>,
    /// The check names whose jobs run the tests.
    tested: Vec<String>,
}

fn refused_call(why: String) -> JobOutcome {
    JobOutcome {
        tests: true,
        refusal: None,
        names: Err(why),
        tested: Vec::new(),
    }
}

fn job_checks(
    parsed: &BTreeMap<String, Node>,
    path: &str,
    id: &str,
    job: &Node,
    runners: &[Vec<String>],
) -> JobOutcome {
    let Some(called) = job.get("uses") else {
        return plain_job(id, job, runners);
    };
    let Some(called) = called.as_str() else {
        return refused_call("its uses: value is not a plain path".into());
    };
    let local = called
        .strip_prefix("./")
        .filter(|path| path.starts_with(".github/workflows/") && !path.contains('@'));
    let Some((target, workflow)) = local.and_then(|local| parsed.get_key_value(local)) else {
        // An unread workflow may run the tests; never count it, and say why.
        return refused_call(format!(
            "it calls the reusable workflow {called}, which init cannot read"
        ));
    };
    if target == path {
        return refused_call("it calls its own workflow".into());
    }
    let caller = match display_name(id, job) {
        Ok(name) => name,
        Err(why) => return refused_call(why),
    };
    if job.get("strategy").is_some() {
        return refused_call("it calls a reusable workflow with a matrix".into());
    }
    let mut outcome = JobOutcome {
        tests: false,
        refusal: job_conditions(job),
        names: Ok(Vec::new()),
        tested: Vec::new(),
    };
    let mut names = Vec::new();
    let mut inner_refusal = None;
    if let Some(Node::Map(jobs)) = workflow.get("jobs") {
        for (inner_id, inner) in jobs {
            if inner.get("uses").is_some() {
                return refused_call(format!(
                    "its reusable workflow {called} calls another reusable workflow"
                ));
            }
            let inner = plain_job(inner_id, inner, runners);
            let inner_names = match inner.names {
                Ok(inner_names) => inner_names,
                Err(why) => {
                    return refused_call(format!("in {called}, job {inner_id}: {why}"));
                }
            };
            let prefixed: Vec<String> = inner_names
                .iter()
                .map(|name| format!("{caller} / {name}"))
                .collect();
            if inner.tests {
                outcome.tests = true;
                inner_refusal = inner_refusal.or(inner.refusal);
                outcome.tested.extend(prefixed.iter().cloned());
            }
            names.extend(prefixed);
        }
    }
    outcome.refusal = outcome.refusal.or(inner_refusal);
    outcome.names = Ok(names);
    outcome
}

/// The outcome of a job that runs steps.
fn plain_job(id: &str, job: &Node, runners: &[Vec<String>]) -> JobOutcome {
    let mut tests = false;
    let mut refusal = job_conditions(job);
    if let Some(Node::Seq(steps)) = job.get("steps") {
        for step in steps {
            let Some(script) = step.get("run").and_then(Node::as_str) else {
                continue;
            };
            if !runs_tests(script, runners) {
                continue;
            }
            tests = true;
            if refusal.is_none() {
                refusal = step_conditions(step);
            }
        }
    }
    let names = check_names(id, job);
    let tested = match &names {
        Ok(names) if tests => names.clone(),
        _ => Vec::new(),
    };
    JobOutcome {
        tests,
        refusal,
        names,
        tested,
    }
}

fn job_conditions(job: &Node) -> Option<String> {
    if job.get("if").is_some() {
        return Some("it has an if: condition, so it may not run on every pull request".into());
    }
    match job.get("continue-on-error") {
        None => None,
        Some(Node::Str { text, plain: true }) if text == "false" => None,
        Some(_) => {
            Some("it has continue-on-error, so a test failure may not fail the check".into())
        }
    }
}

fn step_conditions(step: &Node) -> Option<String> {
    if step.get("if").is_some() {
        return Some("its test step has an if: condition, so the tests may not run".into());
    }
    match step.get("continue-on-error") {
        None => None,
        Some(Node::Str { text, plain: true }) if text == "false" => None,
        Some(_) => Some(
            "its test step has continue-on-error, so a test failure may not fail the check".into(),
        ),
    }
}

/// The word sequences that run tests: the known runners and the repository's test command.
fn runners(command: Option<&str>) -> Vec<Vec<String>> {
    let mut runners: Vec<Vec<String>> = RUNNERS
        .iter()
        .map(|words| words.iter().map(|word| word.to_string()).collect())
        .collect();
    if let Some(words) = command.map(words).filter(|words| !words.is_empty()) {
        runners.push(words);
    }
    runners
}

fn words(script: &str) -> Vec<String> {
    script
        .split(|c: char| c.is_whitespace() || ";|&()`".contains(c))
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

fn runs_tests(script: &str, runners: &[Vec<String>]) -> bool {
    // `cargo +stable test` runs `cargo test`.
    let words: Vec<String> = words(script)
        .into_iter()
        .filter(|word| !word.starts_with('+'))
        .collect();
    runners.iter().any(|runner| {
        words
            .windows(runner.len())
            .any(|window| window == runner.as_slice())
    })
}

/// The name of a job before matrix values, or why it cannot be known.
fn display_name(id: &str, job: &Node) -> Result<String, String> {
    match job.get("name") {
        None => Ok(id.to_string()),
        Some(Node::Str { text, .. }) if !text.contains("${{") => Ok(text.clone()),
        Some(Node::Str { .. }) => Err("its name holds an expression".into()),
        Some(_) => Err("its name is not a string".into()),
    }
}

/// The check names that GitHub shows for a job: the name, or the job id, and for a matrix one
/// name for each combination.
fn check_names(id: &str, job: &Node) -> Result<Vec<String>, String> {
    let combinations = match job.get("strategy").and_then(|s| s.get("matrix")) {
        None => vec![Vec::new()],
        Some(matrix) => combinations(matrix)?,
    };
    let template = match job.get("name") {
        None => id.to_string(),
        Some(Node::Str { text, .. }) => text.clone(),
        Some(_) => return Err("its name is not a string".into()),
    };
    let mut names = Vec::new();
    for combination in &combinations {
        let name = if template.contains("${{") {
            substitute(&template, combination)?
        } else if combination.is_empty() {
            template.clone()
        } else {
            let values: Vec<&str> = combination.iter().map(|(_, v)| v.as_str()).collect();
            format!("{template} ({})", values.join(", "))
        };
        names.push(name);
    }
    Ok(names)
}

/// A name with each `${{ matrix.<key> }}` replaced by its value.
fn substitute(template: &str, combination: &[(String, String)]) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("${{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        let end = after
            .find("}}")
            .ok_or("its name holds an unclosed expression")?;
        let expression = after[..end].trim();
        let value = expression
            .strip_prefix("matrix.")
            .and_then(|key| combination.iter().find(|(k, _)| k == key))
            .map(|(_, value)| value)
            .ok_or_else(|| {
                format!("its name holds ${{{{ {expression} }}}}, which init cannot resolve")
            })?;
        out.push_str(value);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

type Combination = Vec<(String, String)>;

/// The matrix combinations in GitHub's order, after `exclude` and `include`.
fn combinations(matrix: &Node) -> Result<Vec<Combination>, String> {
    let Node::Map(entries) = matrix else {
        return Err("its matrix comes from an expression".into());
    };
    let mut keys: Vec<(String, Vec<String>)> = Vec::new();
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    for (key, value) in entries {
        match key.as_str() {
            "include" => include = pairs_list(value)?,
            "exclude" => exclude = pairs_list(value)?,
            _ => {
                let Node::Seq(items) = value else {
                    return Err(format!("its matrix key {key} is not a list"));
                };
                let values = items
                    .iter()
                    .map(matrix_value)
                    .collect::<Result<Vec<_>, _>>()?;
                if values.is_empty() {
                    return Err(format!("its matrix key {key} is an empty list"));
                }
                keys.push((key.clone(), values));
            }
        }
    }
    if keys.is_empty() {
        if include.is_empty() {
            return Err("its matrix has no values".into());
        }
        return Ok(include);
    }
    let mut product: Vec<Combination> = vec![Vec::new()];
    for (key, values) in &keys {
        product = product
            .into_iter()
            .flat_map(|combination| {
                values.iter().map(move |value| {
                    let mut next = combination.clone();
                    next.push((key.clone(), value.clone()));
                    next
                })
            })
            .collect();
    }
    product.retain(|combination| {
        !exclude.iter().any(|rule| {
            rule.iter()
                .all(|(k, v)| combination.iter().any(|(ck, cv)| ck == k && cv == v))
        })
    });
    let original = |key: &str| keys.iter().any(|(k, _)| k == key);
    let mut added = Vec::new();
    for rule in include {
        let mut fits = false;
        for combination in &mut product {
            let compatible = rule
                .iter()
                .filter(|(k, _)| original(k))
                .all(|(k, v)| combination.iter().any(|(ck, cv)| ck == k && cv == v));
            if !compatible {
                continue;
            }
            fits = true;
            for (k, v) in rule.iter().filter(|(k, _)| !original(k)) {
                match combination.iter_mut().find(|(ck, _)| ck == k) {
                    Some(slot) => slot.1 = v.clone(),
                    None => combination.push((k.clone(), v.clone())),
                }
            }
        }
        if !fits {
            added.push(rule);
        }
    }
    product.extend(added);
    Ok(product)
}

fn pairs_list(value: &Node) -> Result<Vec<Combination>, String> {
    let items = match value {
        Node::Seq(items) => items,
        Node::Str { text, .. } if text.contains("${{") => {
            return Err("its matrix include or exclude comes from an expression".into());
        }
        _ => return Err("its matrix include or exclude is not a list".into()),
    };
    items
        .iter()
        .map(|item| match item {
            Node::Map(pairs) => pairs
                .iter()
                .map(|(k, v)| Ok((k.clone(), matrix_value(v)?)))
                .collect(),
            _ => Err("its matrix include or exclude holds a non-mapping".into()),
        })
        .collect()
}

/// A matrix value as GitHub shows it in a check name, or why it cannot be known.
fn matrix_value(node: &Node) -> Result<String, String> {
    let Node::Str { text, plain } = node else {
        return Err("its matrix holds a value that is not a single word or number".into());
    };
    if text.contains("${{") {
        return Err("its matrix holds an expression".into());
    }
    // YAML reads `3.10` as the number 3.1. Only a number that reads back the same is exact.
    if *plain
        && text.parse::<f64>().is_ok()
        && text.parse::<i64>().is_err()
        && text.parse::<f64>().map(|n| n.to_string()).as_deref() != Ok(text.as_str())
    {
        return Err(format!(
            "its matrix value {text} is a number that YAML may show another way"
        ));
    }
    Ok(text.clone())
}

// ---------------------------------------------------------------------------------------------
// A strict reader for the block YAML of workflows.

/// A YAML value of the subset that the reader accepts.
#[derive(Debug, Clone, PartialEq)]
enum Node {
    Null,
    Str { text: String, plain: bool },
    Seq(Vec<Node>),
    Map(Vec<(String, Node)>),
}

impl Node {
    fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Map(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Node::Str { text, .. } => Some(text),
            _ => None,
        }
    }
}

struct Line {
    indent: usize,
    tab: bool,
    text: String,
    raw: usize,
}

struct Parser<'a> {
    raw: Vec<&'a str>,
    lines: Vec<Line>,
    at: usize,
}

/// Reads a workflow, or says why the reader cannot read it exactly.
fn parse(text: &str) -> Result<Node, String> {
    let raw: Vec<&str> = text.lines().collect();
    let mut lines = Vec::new();
    for (index, line) in raw.iter().enumerate() {
        let code = strip_comment(line).trim_end();
        if code.trim().is_empty() {
            continue;
        }
        let spaces = code.len() - code.trim_start_matches(' ').len();
        lines.push(Line {
            indent: spaces,
            tab: code[spaces..].starts_with('\t'),
            text: code.trim().to_string(),
            raw: index,
        });
    }
    if lines.first().is_some_and(|line| line.text == "---") {
        lines.remove(0);
    }
    let mut parser = Parser { raw, lines, at: 0 };
    let node = parser.block(None, false)?;
    if let Some(line) = parser.lines.get(parser.at) {
        return Err(unreadable(line, "it is outside the structure"));
    }
    Ok(node)
}

fn unreadable(line: &Line, why: &str) -> String {
    format!("init cannot read line {} exactly: {why}", line.raw + 1)
}

/// A line without its comment, when the comment starts outside quotes.
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (at, ch) in line.char_indices() {
        match (quote, ch) {
            (None, '\'' | '"') => quote = Some(ch),
            (Some(open), _) if ch == open => quote = None,
            (None, '#') if at == 0 || line[..at].ends_with([' ', '\t']) => return &line[..at],
            _ => {}
        }
    }
    line
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Line> {
        self.lines.get(self.at)
    }

    /// The value below a key or an item: a deeper block, a sequence at the key's own indent,
    /// or nothing.
    fn block(&mut self, parent: Option<usize>, same_level_items: bool) -> Result<Node, String> {
        let Some(line) = self.peek() else {
            return Ok(Node::Null);
        };
        if line.tab {
            return Err(unreadable(line, "it is indented with a tab"));
        }
        let indent = line.indent;
        match parent {
            Some(parent) if indent > parent => self.at_indent(indent),
            Some(parent) if same_level_items && indent == parent && is_item(&line.text) => {
                self.sequence(indent)
            }
            Some(_) => Ok(Node::Null),
            None => self.at_indent(indent),
        }
    }

    fn at_indent(&mut self, indent: usize) -> Result<Node, String> {
        let line = self.peek().expect("a line is there");
        if is_item(&line.text) {
            self.sequence(indent)
        } else if split_key(&line.text).is_some() {
            self.mapping(indent)
        } else {
            let line = &self.lines[self.at];
            let node = scalar(&line.text).map_err(|why| unreadable(line, &why))?;
            self.at += 1;
            self.no_deeper(indent)?;
            Ok(node)
        }
    }

    /// Refuses a deeper line after a one-line value, such as a plain scalar on two lines.
    fn no_deeper(&self, indent: usize) -> Result<(), String> {
        match self.peek() {
            Some(next) if next.indent > indent => {
                Err(unreadable(next, "a value continues on the next line"))
            }
            _ => Ok(()),
        }
    }

    fn sequence(&mut self, indent: usize) -> Result<Node, String> {
        let mut items = Vec::new();
        while let Some(line) = self.peek() {
            if line.tab {
                return Err(unreadable(line, "it is indented with a tab"));
            }
            if line.indent < indent || !is_item(&line.text) {
                break;
            }
            if line.indent > indent {
                return Err(unreadable(line, "its indentation does not match"));
            }
            let rest = line.text[1..].trim_start().to_string();
            if rest.is_empty() {
                self.at += 1;
                items.push(self.block(Some(indent), false)?);
                continue;
            }
            // `- key: value` starts a mapping at the column of `key`.
            let column = indent + (line.text.len() - rest.len());
            let raw = line.raw;
            self.lines[self.at] = Line {
                indent: column,
                tab: false,
                text: rest,
                raw,
            };
            items.push(self.at_indent(column)?);
        }
        Ok(Node::Seq(items))
    }

    fn mapping(&mut self, indent: usize) -> Result<Node, String> {
        let mut pairs: Vec<(String, Node)> = Vec::new();
        while let Some(line) = self.peek() {
            if line.tab {
                return Err(unreadable(line, "it is indented with a tab"));
            }
            if line.indent < indent || (line.indent == indent && is_item(&line.text)) {
                break;
            }
            if line.indent > indent {
                return Err(unreadable(line, "its indentation does not match"));
            }
            let (key, rest) = split_key(&line.text)
                .ok_or_else(|| unreadable(line, "it is not a key: value line"))?;
            let key = key.map_err(|why| unreadable(line, &why))?;
            if pairs.iter().any(|(k, _)| *k == key) {
                return Err(unreadable(line, "it repeats a key"));
            }
            let rest = rest.to_string();
            let raw = line.raw;
            self.at += 1;
            let value = if rest.is_empty() {
                self.block(Some(indent), true)?
            } else if rest.starts_with(['|', '>']) {
                self.block_scalar(indent, raw, &rest)?
            } else {
                let line = &self.lines[self.at - 1];
                let value = if let Some(inner) = rest.strip_prefix('[') {
                    flow_sequence(inner)
                } else if rest == "{}" {
                    Ok(Node::Map(Vec::new()))
                } else {
                    scalar(&rest)
                }
                .map_err(|why| unreadable(line, &why))?;
                self.no_deeper(indent)?;
                value
            };
            pairs.push((key, value));
        }
        Ok(Node::Map(pairs))
    }

    /// A `|` or `>` text block: the raw lines below the key that are deeper or blank.
    fn block_scalar(&mut self, indent: usize, raw: usize, header: &str) -> Result<Node, String> {
        let valid = header.len() <= 3
            && header[1..]
                .chars()
                .all(|c| c == '-' || c == '+' || c.is_ascii_digit());
        if !valid {
            return Err(unreadable(
                &self.lines[self.at - 1],
                "its text block header is not plain",
            ));
        }
        let mut end = raw + 1;
        while let Some(line) = self.raw.get(end) {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            if line.trim().is_empty() || spaces > indent {
                end += 1;
            } else {
                break;
            }
        }
        let text = self.raw[raw + 1..end].join("\n");
        while self.peek().is_some_and(|line| line.raw < end) {
            self.at += 1;
        }
        Ok(Node::Str { text, plain: false })
    }
}

/// A key, or why it is not plain, and the rest of its line.
type KeyLine<'a> = (Result<String, String>, &'a str);

/// The key and the rest of a `key: value` line, or `None` for a line with no key.
fn split_key(text: &str) -> Option<KeyLine<'_>> {
    if let Some(quote) = text.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let close = text[1..].find(quote)? + 1;
        let rest = text[close + 1..].strip_prefix(':')?;
        if !(rest.is_empty() || rest.starts_with(' ')) {
            return None;
        }
        let key = &text[1..close];
        let key = if key.contains('\\') {
            Err("a quoted key holds a backslash".to_string())
        } else {
            Ok(key.to_string())
        };
        return Some((key, rest.trim()));
    }
    let at = text
        .match_indices(':')
        .map(|(at, _)| at)
        .find(|at| text[at + 1..].is_empty() || text[at + 1..].starts_with(' '))?;
    let key = &text[..at];
    let key = if key.is_empty()
        || key.starts_with(['?', '&', '*', '!', '{', '[', '|', '>', '%', '@', '`'])
        || key == "<<"
    {
        Err("its key is not a plain word".to_string())
    } else {
        Ok(key.trim_end().to_string())
    };
    Some((key, text[at + 1..].trim()))
}

fn flow_sequence(inner: &str) -> Result<Node, String> {
    let inner = inner
        .strip_suffix(']')
        .ok_or("a [ list does not end on its line")?;
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut parts = Vec::new();
    for ch in inner.chars() {
        match (quote, ch) {
            (None, '\'' | '"') => {
                quote = Some(ch);
                current.push(ch);
            }
            (Some(open), _) if ch == open => {
                quote = None;
                current.push(ch);
            }
            (None, ',') => parts.push(std::mem::take(&mut current)),
            (None, '[' | ']' | '{' | '}') => return Err("a [ list holds a nested list".into()),
            _ => current.push(ch),
        }
    }
    parts.push(current);
    let last = parts.len() - 1;
    for (index, part) in parts.into_iter().enumerate() {
        let part = part.trim();
        if part.is_empty() {
            if index == last {
                continue;
            }
            return Err("a [ list has an empty item".into());
        }
        items.push(scalar(part)?);
    }
    Ok(Node::Seq(items))
}

fn scalar(text: &str) -> Result<Node, String> {
    if let Some(inner) = text.strip_prefix('"') {
        let inner = inner
            .strip_suffix('"')
            .ok_or("a quoted value does not end on its line")?;
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '"' => return Err("a quoted value holds a bare quote".into()),
                '\\' => match chars.next() {
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some('/') => out.push('/'),
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    _ => {
                        return Err("a quoted value holds an escape that init does not read".into());
                    }
                },
                _ => out.push(ch),
            }
        }
        return Ok(Node::Str {
            text: out,
            plain: false,
        });
    }
    if let Some(inner) = text.strip_prefix('\'') {
        let inner = inner
            .strip_suffix('\'')
            .ok_or("a quoted value does not end on its line")?;
        if inner.replace("''", "").contains('\'') {
            return Err("a quoted value holds a bare quote".into());
        }
        return Ok(Node::Str {
            text: inner.replace("''", "'"),
            plain: false,
        });
    }
    if text.starts_with(['&', '*', '!', '|', '>', '%', '@', '`', '{', '[', '?']) {
        return Err("it uses an anchor, an alias, a tag or a flow mapping".into());
    }
    if text.contains(": ") || text.ends_with(':') {
        return Err("a plain value holds \": \"".into());
    }
    if text == "~" || text == "null" {
        return Ok(Node::Null);
    }
    Ok(Node::Str {
        text: text.to_string(),
        plain: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PR: &str = "on: [pull_request]\n";

    /// One workflow file, the test command, and the expected checks and skip reasons.
    struct Row {
        name: &'static str,
        files: &'static [(&'static str, &'static str)],
        command: Option<&'static str>,
        checks: &'static [&'static str],
        skipped: &'static [&'static str],
    }

    fn found(row: &Row) -> Found {
        let files = row
            .files
            .iter()
            .map(|(path, text)| {
                let text = text.replace("@PR@", PR);
                (format!("{WORKFLOWS}/{path}"), Ok(text))
            })
            .collect();
        evaluate(&files, row.command)
    }

    #[test]
    fn detection_counts_only_checks_that_surely_run_the_tests_on_each_pull_request() {
        let rows = [
            Row {
                name: "a pull request job that runs cargo test",
                files: &[(
                    "ci.yml",
                    "name: CI\non:\n  pull_request:\n  push:\n    branches: [main]\njobs:\n  tests:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n      - run: cargo test --workspace\n",
                )],
                command: None,
                checks: &["tests"],
                skipped: &[],
            },
            Row {
                name: "a job name wins over the job id, and a block script counts",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  t:\n    name: Unit tests\n    steps:\n      - name: Test\n        run: |\n          pnpm install\n          pnpm test -- --run\n",
                )],
                command: None,
                checks: &["Unit tests"],
                skipped: &[],
            },
            Row {
                name: "a job that runs no tests gives no check",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  lint:\n    steps:\n      - run: cargo clippy -- -D warnings\n",
                )],
                command: None,
                checks: &[],
                skipped: &[],
            },
            Row {
                name: "the repository test command counts as a runner",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  check:\n    steps:\n      - run: make check-all\n",
                )],
                command: Some("make check-all"),
                checks: &["check"],
                skipped: &[],
            },
            Row {
                name: "matrix values append in key order",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  tests:\n    strategy:\n      matrix:\n        os: [ubuntu-latest, windows-latest]\n        node:\n          - 20\n          - '22'\n    steps:\n      - run: npx vitest run\n",
                )],
                command: None,
                checks: &[
                    "tests (ubuntu-latest, 20)",
                    "tests (ubuntu-latest, 22)",
                    "tests (windows-latest, 20)",
                    "tests (windows-latest, 22)",
                ],
                skipped: &[],
            },
            Row {
                name: "matrix exclude drops a combination and include extends or adds one",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  tests:\n    strategy:\n      matrix:\n        os: [linux, mac]\n        rust: [stable, beta]\n        exclude:\n          - os: mac\n            rust: beta\n        include:\n          - os: linux\n            rust: stable\n            extra: lint\n          - os: windows\n            rust: stable\n    steps:\n      - run: cargo nextest run\n",
                )],
                command: None,
                checks: &[
                    "tests (linux, stable, lint)",
                    "tests (linux, beta)",
                    "tests (mac, stable)",
                    "tests (windows, stable)",
                ],
                skipped: &[],
            },
            Row {
                name: "a name with matrix expressions shows no appended values",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  tests:\n    name: test on ${{ matrix.os }}\n    strategy:\n      matrix:\n        os: [linux, mac]\n    steps:\n      - run: cargo test\n",
                )],
                command: None,
                checks: &["test on linux", "test on mac"],
                skipped: &[],
            },
            Row {
                name: "a matrix from an expression does not count",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  tests:\n    strategy:\n      matrix: ${{ fromJSON(needs.plan.outputs.matrix) }}\n    steps:\n      - run: cargo test\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/ci.yml job tests: its matrix comes from an expression",
                ],
            },
            Row {
                name: "a name with another expression does not count",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  tests:\n    name: tests ${{ github.ref }}\n    steps:\n      - run: cargo test\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/ci.yml job tests: its name holds ${{ github.ref }}, which init cannot resolve",
                ],
            },
            Row {
                name: "a matrix number that YAML reads another way does not count",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  tests:\n    strategy:\n      matrix:\n        python: [3.10]\n    steps:\n      - run: npm test\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/ci.yml job tests: its matrix value 3.10 is a number that YAML may show another way",
                ],
            },
            Row {
                name: "a merge_group-only job counts",
                files: &[(
                    "queue.yml",
                    "on:\n  merge_group:\njobs:\n  tests:\n    steps:\n      - run: cargo test\n",
                )],
                command: None,
                checks: &["tests"],
                skipped: &[],
            },
            Row {
                name: "a push-only job does not count",
                files: &[(
                    "main.yml",
                    "on:\n  push:\n    branches: [main]\njobs:\n  tests:\n    steps:\n      - run: cargo test\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/main.yml job tests: the workflow runs on push only, not on pull_request or merge_group",
                ],
            },
            Row {
                name: "a schedule-only job does not count",
                files: &[(
                    "nightly.yml",
                    "on:\n  schedule:\n    - cron: '0 3 * * *'\njobs:\n  tests:\n    steps:\n      - run: pnpm run test\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/nightly.yml job tests: the workflow runs on schedule only, not on pull_request or merge_group",
                ],
            },
            Row {
                name: "pull_request_target does not count",
                files: &[(
                    "t.yml",
                    "on: pull_request_target\njobs:\n  tests:\n    steps:\n      - run: cargo test\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/t.yml job tests: the workflow runs on pull_request_target only, not on pull_request or merge_group",
                ],
            },
            Row {
                name: "a paths filter does not count",
                files: &[(
                    "ci.yml",
                    "on:\n  pull_request:\n    paths: ['src/**']\njobs:\n  tests:\n    steps:\n      - run: cargo test\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/ci.yml job tests: its pull_request trigger has a paths filter, so the check does not run on every pull request",
                ],
            },
            Row {
                name: "a job if: condition does not count",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  tests:\n    if: github.actor != 'bot'\n    steps:\n      - run: cargo test\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/ci.yml job tests: it has an if: condition, so it may not run on every pull request",
                ],
            },
            Row {
                name: "a readable local reusable workflow counts with both names",
                files: &[
                    (
                        "ci.yml",
                        "@PR@jobs:\n  rust:\n    uses: ./.github/workflows/tests.yml\n",
                    ),
                    (
                        "tests.yml",
                        "on: workflow_call\njobs:\n  unit:\n    steps:\n      - run: cargo test\n  docs:\n    steps:\n      - run: cargo doc\n",
                    ),
                ],
                command: None,
                checks: &["rust / unit"],
                skipped: &[],
            },
            Row {
                name: "a reusable workflow in another repository does not count",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  rust:\n    uses: example/shared/.github/workflows/rust.yml@v1\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/ci.yml job rust: it calls the reusable workflow example/shared/.github/workflows/rust.yml@v1, which init cannot read",
                ],
            },
            Row {
                name: "a missing local reusable workflow does not count",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  rust:\n    uses: ./.github/workflows/gone.yml\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/ci.yml job rust: it calls the reusable workflow ./.github/workflows/gone.yml, which init cannot read",
                ],
            },
            Row {
                name: "a file with an anchor is not read",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  tests: &base\n    steps:\n      - run: cargo test\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/ci.yml: init cannot read line 3 exactly: it uses an anchor, an alias, a tag or a flow mapping",
                ],
            },
            Row {
                name: "a flow mapping is not read",
                files: &[(
                    "ci.yml",
                    "@PR@jobs:\n  tests: {steps: [{run: cargo test}]}\n",
                )],
                command: None,
                checks: &[],
                skipped: &[
                    ".github/workflows/ci.yml: init cannot read line 3 exactly: it uses an anchor, an alias, a tag or a flow mapping",
                ],
            },
            Row {
                name: "two workflows give one list without repeats",
                files: &[
                    (
                        "a.yml",
                        "@PR@jobs:\n  tests:\n    steps:\n      - run: cargo test # all\n",
                    ),
                    (
                        "b.yml",
                        "on:\n  - pull_request\n  - merge_group\njobs:\n  tests:\n    steps:\n      - run: \"cargo test\"\n  e2e:\n    name: 'e2e'\n    steps:\n      - run: npx jest e2e\n",
                    ),
                ],
                command: None,
                checks: &["tests", "e2e"],
                skipped: &[],
            },
        ];
        for row in &rows {
            let found = found(row);
            assert_eq!(found.checks, row.checks, "{}: {found:?}", row.name);
            assert_eq!(found.skipped, row.skipped, "{}: {found:?}", row.name);
        }
    }

    #[test]
    fn more_checks_than_the_config_holds_count_none() {
        let values: Vec<String> = (0..17).map(|n| format!("s{n}")).collect();
        let text = format!(
            "{PR}jobs:\n  tests:\n    strategy:\n      matrix:\n        shard: [{}]\n    steps:\n      - run: cargo test\n",
            values.join(", ")
        );
        let files = [(format!("{WORKFLOWS}/ci.yml"), Ok(text))]
            .into_iter()
            .collect();
        let found = evaluate(&files, None);
        assert!(found.checks.is_empty(), "{found:?}");
        assert_eq!(
            found.skipped,
            ["17 checks run the tests, and test.ciChecks holds at most 16"]
        );
        assert_eq!(found.produced.len(), 17);
    }

    #[test]
    fn the_reader_reads_block_yaml_exactly() {
        let text = "---\nname: \"a \\\"q\\\" b\"\non:\n  push:\n    branches:\n    - main\njobs:\n  x:\n    steps:\n    - run: >-\n        echo a\n\n        echo b\n      env:\n        A: 'it''s'\n    - uses: a/b@v1\n";
        let node = parse(text).unwrap();
        assert_eq!(node.get("name").unwrap().as_str(), Some("a \"q\" b"));
        let steps = node
            .get("jobs")
            .unwrap()
            .get("x")
            .unwrap()
            .get("steps")
            .unwrap();
        let Node::Seq(steps) = steps else {
            panic!("{steps:?}")
        };
        assert_eq!(steps.len(), 2);
        assert_eq!(
            steps[0].get("run").unwrap().as_str(),
            Some("        echo a\n\n        echo b")
        );
        assert_eq!(
            steps[0].get("env").unwrap().get("A").unwrap().as_str(),
            Some("it's")
        );
        for bad in [
            "a: 1\na: 2\n",
            "a:\n\tb: 1\n",
            "a: b\n  c\n",
            "a: \"\\x41\"\n",
            "a: *ref\n",
            "<<: x\n",
            "a: [1, [2]]\n",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn doctor_suggests_the_setting_and_reports_stale_names() {
        let ci = "@PR@jobs:\n  tests:\n    steps:\n      - run: cargo test\n  lint:\n    steps:\n      - run: cargo clippy\n";
        let rows: [(&str, Option<&str>, &str, &[&str]); 6] = [
            (
                "no key, and CI runs the tests",
                Some(r#"{"test":{"command":"cargo test"}}"#),
                ci,
                &[
                    r#"broad-tests: note: CI runs the tests on each pull request in tests. To run only the changed tests locally, add "broadTests": "ci" and "ciChecks": ["tests"] to test in .adlc/config.json"#,
                ],
            ),
            (
                "no config, and no CI test job",
                None,
                "@PR@jobs:\n  lint:\n    steps:\n      - run: cargo clippy\n",
                &["broad-tests: local (no CI job surely runs the tests on each pull request)"],
            ),
            (
                "local by choice",
                Some(r#"{"test":{"command":"cargo test","broadTests":"local"}}"#),
                ci,
                &["broad-tests: local (set by test.broadTests)"],
            ),
            (
                "every configured name is produced, by any job",
                Some(r#"{"test":{"broadTests":"ci","ciChecks":["tests","lint"]}}"#),
                ci,
                &["broad-tests: ok (CI runs the broad tests in tests, lint)"],
            ),
            (
                "a stale name",
                Some(r#"{"test":{"broadTests":"ci","ciChecks":["tests (ubuntu-latest)"]}}"#),
                ci,
                &[
                    r#"broad-tests: warning: test.ciChecks names "tests (ubuntu-latest)", which no workflow job produces. Fix: set test.ciChecks to the CI checks that run the tests, such as ["tests"], or remove test.broadTests and test.ciChecks"#,
                ],
            ),
            (
                "an invalid setting",
                Some(r#"{"test":{"broadTests":"ci"}}"#),
                ci,
                &[
                    r#"broad-tests: warning: .adlc/config.json: test.broadTests is "ci", and test.ciChecks is missing. Fix: Set test.broadTests to "ci" and test.ciChecks to a list of 1 to 16 CI check names, such as ["tests (ubuntu-latest)"], or remove both to run the broad tests locally, then call done."#,
                ],
            ),
        ];
        for (name, config, workflow, expected) in rows {
            let files = [(
                format!("{WORKFLOWS}/ci.yml"),
                Ok(workflow.replace("@PR@", PR)),
            )]
            .into_iter()
            .collect();
            let lines = lines_for(config, |command| evaluate(&files, command));
            assert_eq!(lines, expected, "{name}");
        }
    }
}
