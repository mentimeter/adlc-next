//! Prove committed tests need the change and requested extra work needs code.
use crate::{
    PackError,
    command::{self, Exit},
    config,
    freeze::{self, Record},
    manifest,
    steps::{self, Ctx},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

mod deps;
mod tree;
/// A raw export of a base commit with the checkout's installed dependencies.
pub(crate) use tree::{Tree as BaseExport, resolve as resolve_commit};

#[derive(Clone, Copy, Debug)]
pub struct RunResult {
    pub exit: Exit,
    pub reported_test_failure: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Proof(&'static str),
    Refuse(&'static str),
}
impl Decision {
    pub fn to_json(self) -> Value {
        match self {
            Self::Proof(kind) => json!({"result":"proof", "kind":kind}),
            Self::Refuse(result) => json!({"result":result}),
        }
    }
    fn accepted(self) -> Result<&'static str, PackError> {
        match self {
            Self::Proof(kind) => Ok(kind),
            Self::Refuse("base-proof-no-tests") => Err(PackError::new(
                "No test file changed since the base commit.",
                "Add a test that fails without the change, commit it, then call done.",
            )),
            Self::Refuse("base-proof-passes-on-base") => Err(PackError::new(
                "The tests pass on the base, so they prove nothing.",
                "Add or strengthen a test that fails without the change, commit it, then call done.",
            )),
            Self::Refuse("base-proof-base-red") => Err(PackError::new(
                "The base commit's own tests fail, so failures cannot be told from the change's.",
                "Rebase onto a green base and start a new run, or ask the owner to stop this run with the `confirm` action, kind `stop`.",
            )
            .with_cause("base-proof-base-red")),
            Self::Refuse("base-proof-command-failed") => Err(PackError::new(
                "The test command failed on the base without a recognized test failure. It may have failed before tests ran.",
                "Check the test command and its environment in the base-proof log, then call done.",
            )
            .with_cause("base-proof-command-failed")),
            Self::Refuse("base-proof-passes-at-head") => {
                let mut error = PackError::new(
                    "These new tests already pass, so they prove nothing about the extra work.",
                    "If the request asks for more than the commits do, make a test fail until `build` writes the code, then call done. If it does not, ask the owner to stop this run with the `confirm` action, kind `stop`, commit these tests, and start again.",
                );
                error.kind = crate::ErrorKind::Refusal("base-proof-passes-at-head");
                Err(error)
            }
            Self::Refuse("base-proof-red-at-head") => {
                let mut error = PackError::new(
                    "The commits' own tests fail at their head, so a new test's failure cannot be told apart from theirs.",
                    "Make the commits' tests pass, commit, then ask the owner to stop this run with the `confirm` action, kind `stop`, and start again, or drop the request's extra work.",
                );
                error.kind = crate::ErrorKind::Refusal("base-proof-red-at-head");
                Err(error)
            }
            Self::Refuse(_) => Err(PackError::new(
                "The base proof timed out or was stopped by a signal; this is not proof.",
                "Fix the test command or reduce its runtime, then call done.",
            )),
        }
    }
}

/// Run C compares the saved head alone with the requested tests overlaid.
pub fn decide_with_head(
    tests_required: bool,
    test_count: usize,
    a: RunResult,
    b: RunResult,
    c: Option<(RunResult, RunResult)>,
) -> Decision {
    let decision = decide(tests_required, test_count, a, b);
    if !matches!(decision, Decision::Proof(_)) {
        return decision;
    }
    if let Some((base, with_tests)) = c {
        for (index, run) in [base, with_tests].into_iter().enumerate() {
            match run.exit {
                Exit::TimedOut => return Decision::Refuse("base-proof-timeout"),
                Exit::Signal => return Decision::Refuse("base-proof-signal"),
                Exit::Code(_) => {}
            }
            if index == 0 && base.exit != Exit::Code(0) {
                return Decision::Refuse("base-proof-red-at-head");
            }
        }
        if with_tests.exit == Exit::Code(0) {
            return Decision::Refuse("base-proof-passes-at-head");
        }
    }
    decision
}

/// Pure outcome table, shared with the in-process conformance vectors.
pub fn decide(tests_required: bool, test_count: usize, a: RunResult, b: RunResult) -> Decision {
    if !tests_required {
        return Decision::Proof("no-tests-required");
    }
    if test_count == 0 {
        return Decision::Refuse("base-proof-no-tests");
    }
    for (index, run) in [a, b].into_iter().enumerate() {
        match run.exit {
            Exit::TimedOut => return Decision::Refuse("base-proof-timeout"),
            Exit::Signal => return Decision::Refuse("base-proof-signal"),
            Exit::Code(_) => {}
        }
        // Run B must not run when the base command fails.
        if index == 0 && a.exit != Exit::Code(0) {
            return Decision::Refuse(if a.reported_test_failure {
                "base-proof-base-red"
            } else {
                "base-proof-command-failed"
            });
        }
    }
    if b.exit == Exit::Code(0) {
        Decision::Refuse("base-proof-passes-on-base")
    } else {
        Decision::Proof(if b.reported_test_failure {
            "test-report"
        } else {
            "no-test-report"
        })
    }
}

/// Structured evidence only: command output remains in the run's log files.
#[derive(Debug)]
pub struct Proof {
    base: String,
    head: String,
    command: Option<String>,
    /// The scrubbed scope evidence of the selection.
    scope: Option<Value>,
    tests: Vec<String>,
    run_a: Option<i32>,
    run_b: Option<i32>,
    run_c: Option<(i32, i32)>,
    kind: &'static str,
}
impl Proof {
    pub fn evidence(&self) -> Value {
        let scrub = |s: &str| adlc_evidence::scrub(s, &[]);
        json!({"schema":"adlc.base-proof/1", "base":self.base, "head":self.head,
            "command":self.command.as_deref().map(scrub),
            "scope":self.scope,
            "testPaths":self.tests.iter().take(200).map(|p| scrub(p)).collect::<Vec<_>>(),
            "testPathCount":self.tests.len(), "runA":self.run_a, "runB":self.run_b,
            "runC":self.run_c.map(|(base, with_tests)| json!({"base":base,"withTests":with_tests})), "kind":self.kind})
    }
}

/// The selection's scope evidence with every command and path scrubbed.
fn scrubbed_scope(selected: &config::SelectedTest) -> Option<Value> {
    fn scrub(value: Value) -> Value {
        match value {
            Value::String(text) => Value::String(adlc_evidence::scrub(&text, &[])),
            Value::Array(items) => Value::Array(items.into_iter().map(scrub).collect()),
            Value::Object(fields) => Value::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| (key, scrub(value)))
                    .collect(),
            ),
            other => other,
        }
    }
    selected.scope_evidence().map(scrub)
}

pub(crate) fn test_first(
    ctx: &Ctx,
    base: &str,
    tests: &[String],
    selected: &config::SelectedTest,
) -> Result<Proof, PackError> {
    let base = tree::resolve(ctx.top, base)?;
    let head = tree::resolve(ctx.top, "HEAD")?;
    let mut tree = tree::Tree::new(ctx.top, &base, &head, tests)?;
    tree.validate_tests(tests)?;
    let (a, b, kind) = run_ab(ctx, "test-first", &mut tree, tests, &selected.commands())?;
    tree.validate_tests(tests)?;
    Ok(Proof {
        base,
        head,
        command: Some(selected.label()),
        scope: scrubbed_scope(selected),
        tests: tests.to_vec(),
        run_a: exit_code(a.exit),
        run_b: exit_code(b.exit),
        run_c: None,
        kind,
    })
}

/// Freeze the tests again at build, after the owner accepted a change to `allowed`.
/// The tests at HEAD, overlaid on the tree that `test-first` froze at `previous`, must
/// still fail. Nothing is saved unless they do and the pre-freeze checks pass.
pub fn refreeze(ctx: &Ctx, previous: &str, allowed: &[String]) -> Result<(), PackError> {
    freeze::verify_ticket(ctx.top, ctx.run, ctx.run_dir)?;
    let record = freeze::Frozen::load(ctx.run_dir)?.ok_or_else(|| {
        error("This run has no frozen tests to freeze again.").with_cause("refreeze-state")
    })?;
    let packs = manifest::builtin()?;
    let data = steps::test_data_at_run_base(ctx)?;
    let ticket_path = format!(".adlc/changes/{}/ticket.json", ctx.run);
    for path in freeze::drift(ctx.top, &record) {
        let test = crate::test_data::is_test_or_data(packs, &data, &path);
        if !test || path == ticket_path || !allowed.contains(&path) {
            return Err(PackError::new(
                format!("Frozen `{path}` changed, but the owner allowed changes only to {}.", allowed.join(", ")),
                "Restore that file to its frozen content, commit, then call done. To change another frozen test, ask the owner again with the `confirm` action, kind `refreeze-tests`.",
            )
            .with_cause("frozen-changed"));
        }
        if !ctx.top.join(&path).is_file() {
            return Err(PackError::new(
                format!("Frozen test `{path}` was deleted; a re-freeze may change a frozen test but not remove it."),
                "Restore the test file, commit, then call done.",
            )
            .with_cause("frozen-changed"));
        }
    }
    let files = crate::changes::changed_files(ctx.top, &crate::changes::base(ctx.run_dir)?)?;
    let tests: Vec<_> = files
        .iter()
        .filter(|path| {
            ctx.top.join(path).is_file() && crate::test_data::is_test_or_data(packs, &data, path)
        })
        .cloned()
        .collect();
    let selected = steps::selected_test(ctx.top, &files)?;
    let mut frozen_paths = tests.clone();
    frozen_paths.extend(steps::config_freeze(ctx));
    frozen_paths.push(ticket_path);
    let frozen = freeze::freeze(ctx.top, &frozen_paths)?;
    let previous = tree::resolve(ctx.top, previous)?;
    let head = tree::resolve(ctx.top, "HEAD")?;
    let tree = tree::Tree::new(ctx.top, &previous, &head, &tests)?;
    tree.validate_tests(&tests)?;
    tree.overlay(&tests)?;
    let (ran, _, _) = run_in_tree(ctx, "build", &tree, "test-refreeze", &selected.commands())?;
    tree.verify_tree(&tests, true)?;
    match ran.exit {
        Exit::Code(0) => {
            return Err(PackError::new(
                format!("The test command `{}` passes with the changed tests on the code frozen at test-first, so they no longer show the missing behaviour.", selected.label()),
                "Make the tests fail without the change again, commit them, ask the owner to accept the new change with the `confirm` action, kind `refreeze-tests`, then call done.",
            )
            .with_cause("refreeze-passes"));
        }
        Exit::Code(_) => {}
        _ => {
            return Err(PackError::new(
                "The re-freeze test run timed out or was stopped by a signal; this is not proof.",
                "Fix the test command or reduce its runtime, then call done.",
            ));
        }
    }
    if !freeze::drift(ctx.top, &frozen).is_empty() {
        return Err(
            error("Frozen tests or config changed while the re-freeze ran.")
                .with_cause("frozen-changed"),
        );
    }
    // The config stays frozen here, so a check with no located diagnostic passes through to static-checks.
    steps::test_file_checks(ctx, packs, &tests, &frozen, false)?;
    frozen.save(ctx.top, ctx.run_dir)
}

fn exit_code(exit: Exit) -> Option<i32> {
    match exit {
        Exit::Code(code) => Some(code),
        _ => None,
    }
}

// Jest can report failed tests separately from a suite that never loaded.
fn jest_reports_failed_test(output: &str) -> bool {
    let lines: Vec<_> = output
        .lines()
        .map(crate::mutation::test_report::strip_csi)
        .collect();
    let failed_count = |prefix: &str| {
        lines.iter().any(|line| {
            line.trim().strip_prefix(prefix).is_some_and(|summary| {
                let words: Vec<_> = summary.split_whitespace().collect();
                words.windows(2).any(|pair| {
                    pair[0].parse::<u64>().is_ok_and(|count| count > 0)
                        && pair[1].trim_end_matches(',') == "failed"
                })
            })
        })
    };
    lines.iter().any(|line| line.trim().starts_with("FAIL "))
        && !lines
            .iter()
            .any(|line| line.contains("Test suite failed to run"))
        && failed_count("Test Suites:")
        && failed_count("Tests:")
}

/// Run the selected commands in turn, as one command joined with `&&`. The result is
/// that of the first command that does not pass, or of the last one, with the log id
/// of that command: `id` for the first, `{id}-{n}` after.
fn run_in_tree(
    ctx: &Ctx,
    step: &str,
    tree: &tree::Tree,
    id: &str,
    commands: &[&str],
) -> Result<(RunResult, Option<String>, String), PackError> {
    let mut last = None;
    for (index, command) in commands.iter().enumerate() {
        let run_id = steps::command_id(id, index);
        let (result, first_stderr_line) = run_one_in_tree(ctx, step, tree, id, &run_id, command)?;
        let passed = result.exit == Exit::Code(0);
        last = Some((result, first_stderr_line, run_id));
        if !passed {
            break;
        }
    }
    last.ok_or_else(|| error("No test command was selected."))
}

fn run_one_in_tree(
    ctx: &Ctx,
    step: &str,
    tree: &tree::Tree,
    base_id: &str,
    id: &str,
    command: &str,
) -> Result<(RunResult, Option<String>), PackError> {
    let limits = steps::limits(ctx, step, id)?;
    let target = tree.cargo_target()?;
    let (ran, first_stderr_line) = command::run_test_with_env(
        &tree.path(),
        command,
        &limits,
        &[
            ("CARGO_TARGET_DIR", target.as_os_str()),
            ("GIT_CONFIG_NOSYSTEM", std::ffi::OsStr::new("1")),
            (
                "GIT_CONFIG_GLOBAL",
                std::ffi::OsStr::new(if cfg!(windows) { "NUL" } else { "/dev/null" }),
            ),
            ("GIT_CONFIG_COUNT", std::ffi::OsStr::new("0")),
            ("GIT_ATTR_NOSYSTEM", std::ffi::OsStr::new("1")),
            ("GIT_NO_LAZY_FETCH", std::ffi::OsStr::new("1")),
            ("GIT_NO_REPLACE_OBJECTS", std::ffi::OsStr::new("1")),
        ],
        &[
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG",
            "GIT_EXTERNAL_DIFF",
            "GIT_ATTR_SOURCE",
            "GIT_SHALLOW_FILE",
            "GIT_NAMESPACE",
            "GIT_CEILING_DIRECTORIES",
            "GIT_GRAFT_FILE",
        ],
    )?;
    crate::setup::fixture_not_run(
        &ran,
        &limits,
        &format!("The test command `{command}` ({id})"),
    )?;
    crate::setup::tests_timed_out(
        &ran,
        &limits,
        &format!("The test command `{command}` ({id})"),
    )?;
    Ok((
        RunResult {
            exit: ran.exit,
            reported_test_failure: crate::mutation::test_report::reports_failed_test(&ran.tail)
                || (base_id == "run-a" && jest_reports_failed_test(&ran.tail)),
        },
        first_stderr_line,
    ))
}

fn run_ab(
    ctx: &Ctx,
    step: &str,
    tree: &mut tree::Tree,
    tests: &[String],
    commands: &[&str],
) -> Result<(RunResult, RunResult, &'static str), PackError> {
    let (a, first_stderr_line, a_id) = run_in_tree(ctx, step, tree, "run-a", commands)?;
    if a.exit != Exit::Code(0) {
        let decision = decide(true, tests.len(), a, a);
        if decision == Decision::Refuse("base-proof-command-failed") {
            // The test-first base check keeps its existing fallback behavior.
            if step == "test-first" {
                Decision::Refuse("base-proof-base-red").accepted()?;
            }
            let mut error = decision.accepted().unwrap_err();
            let line = first_stderr_line
                .map(|line| ("First error output", line))
                .or_else(|| {
                    let path = ctx
                        .run_dir
                        .join("output")
                        .join(step)
                        .join(format!("{a_id}.log"));
                    let bytes = command::read_regular(&path).ok()?;
                    let output = String::from_utf8_lossy(&bytes);
                    output
                        .split_inclusive('\n')
                        .filter(|line| line.ends_with('\n') || bytes.len() < command::LOG_BYTES)
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                        .map(|line| ("First output line", line.to_owned()))
                });
            if let Some((label, line)) = line {
                let known = adlc_evidence::known_from_env();
                let known: Vec<_> = known.iter().map(String::as_str).collect();
                let line = adlc_evidence::scrub(&line, &known);
                let line: String = line.chars().take(512).collect();
                error.message.push_str(&format!(" {label}: {line}"));
            }
            if let Some((reason, next)) = tree.missing_dependencies()? {
                error.message.push_str(&reason);
                error.next = next;
            }
            return Err(error);
        }
        decision.accepted()?;
    }
    tree.verify_tree(tests, false)?;
    tree.fresh()?;
    tree.overlay(tests)?;
    let (b, _, _) = run_in_tree(ctx, step, tree, "run-b", commands)?;
    tree.verify_tree(tests, true)?;
    let kind = decide(true, tests.len(), a, b).accepted()?;
    Ok((a, b, kind))
}

/// The original existing work must not acquire new non-metadata work after its head.
pub fn only_run_metadata_between(
    top: &std::path::Path,
    run: &str,
    base: &str,
    head: &str,
) -> Result<bool, PackError> {
    let base = tree::resolve(top, base)?;
    let head = tree::resolve(top, head)?;
    let read = |args: &[&str]| -> Result<std::process::Output, PackError> {
        adlc_evidence::git_output(
            adlc_evidence::git_read_command(top)
                .map_err(|e| error(e.message))?
                .args(args),
            &[],
        )
        .map_err(|e| error(format!("Cannot read existing-work history: {e}.")))
    };
    let ancestor = read(&["merge-base", "--is-ancestor", &base, &head])?;
    if !ancestor.status.success() {
        if ancestor.status.code() == Some(1) {
            return Ok(false);
        }
        return Err(error("Cannot check existing-work history."));
    }
    let history = read(&["rev-list", "--parents", &format!("{base}..{head}")])?;
    if !history.status.success() {
        return Err(error("Cannot read existing-work history."));
    }
    let history = std::str::from_utf8(&history.stdout)
        .map_err(|e| error(format!("Invalid existing-work history: {e}.")))?;
    let prefix = format!(".adlc/changes/{run}/");
    for line in history.lines() {
        let mut ids = line.split_whitespace();
        let commit = ids
            .next()
            .ok_or_else(|| error("Invalid existing-work history."))?;
        let parents: Vec<_> = ids.collect();
        let Some(&first_parent) = parents.first() else {
            return Ok(false);
        };
        let valid =
            |id: &str| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit());
        if !valid(commit) || !parents.iter().all(|parent| valid(parent)) {
            return Err(error("Invalid existing-work commit in history."));
        }
        // A merge can put the recorded branch on either side. Compare it with
        // a parent that contains the recorded head, if there is one. Each side
        // commit is checked separately against its own parent below.
        let mut parent = first_parent;
        if parents.len() > 1 {
            for candidate in parents {
                let ancestor = read(&["merge-base", "--is-ancestor", &base, candidate])?;
                if ancestor.status.success() {
                    parent = candidate;
                    break;
                }
                if ancestor.status.code() != Some(1) {
                    return Err(error("Cannot check existing-work merge history."));
                }
            }
        }
        let diff = adlc_signals::diff_between(top, parent, commit).map_err(|e| {
            error(format!(
                "Cannot read paths after the existing-work head: {e}."
            ))
        })?;
        if diff.files.iter().any(|file| {
            file.binary
                || file.mode_changed
                || file.symlink_changed
                || matches!(
                    file.status,
                    adlc_signals::Status::ModeOnly | adlc_signals::Status::Renamed { .. }
                )
                || !file
                    .path
                    .strip_prefix(&prefix)
                    .is_some_and(adlc_evidence::run_data::listed)
        }) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The core supplies its checked merge-base and the same frozen context as test-first.
pub fn check(ctx: &Ctx, base: &str) -> Result<Proof, PackError> {
    freeze::verify_ticket(ctx.top, ctx.run, ctx.run_dir)?;
    if freeze::Frozen::load(ctx.run_dir)?.is_some() {
        Record::load(ctx.run_dir)?.verify_at(ctx)?;
    }
    let ticket_path = format!(".adlc/changes/{}/ticket.json", ctx.run);
    let ticket =
        adlc_ticket::ticket::load(&ctx.top.join(&ticket_path), ctx.run).map_err(steps::problems)?;
    let packs = manifest::builtin()?;
    config::static_checks(ctx.top, packs)?;
    let data = steps::test_data_at_run_base(ctx)?;
    let base = tree::resolve(ctx.top, base)?;
    let head = tree::resolve(ctx.top, "HEAD")?;
    let mut proof = Proof {
        base,
        head,
        command: None,
        scope: None,
        tests: Vec::new(),
        run_a: None,
        run_b: None,
        run_c: None,
        kind: "no-tests-required",
    };
    let head_run = if let Some(work) = &ctx.existing_work {
        if work.intent_source == "request" {
            let diff = adlc_signals::diff_between(ctx.top, &work.head, &proof.head)
                .map_err(|e| error(format!("Cannot read new request test paths: {e}.")))?;
            let mut paths = BTreeSet::new();
            for file in diff.files {
                if let adlc_signals::Status::Renamed { from } = file.status {
                    paths.insert(from);
                }
                paths.insert(file.path);
            }
            let tests: Vec<_> = paths
                .into_iter()
                .filter(|path| crate::test_data::is_test_or_data(packs, &data, path))
                .collect();
            (!tests.is_empty()).then_some((&work.head, tests))
        } else {
            None
        }
    } else {
        None
    };
    if head_run.is_none()
        && ctx.tests_required
        && ctx.config_only_no_test
        && let Some(work) = &ctx.existing_work
        && adlc_signals::config_only_between(ctx.top, &proof.base, &work.head, ctx.run)
            .map_err(|e| error(format!("Cannot check existing config changes: {e}.")))?
        && adlc_signals::config_only_between(ctx.top, &proof.base, &proof.head, ctx.run)
            .map_err(|e| error(format!("Cannot check current config changes: {e}.")))?
        && only_run_metadata_between(ctx.top, ctx.run, &work.head, &proof.head)?
    {
        steps::freeze_config_only(ctx, &proof.head)?;
        proof.kind = "config-only-no-test";
        return Ok(proof);
    }
    if head_run.is_none() && !ctx.tests_required && ticket["tests"]["required"] == false {
        steps::freeze_without_tests(ctx, &ticket)?;
        return Ok(proof);
    }
    let diff = adlc_signals::diff_between(ctx.top, &proof.base, &proof.head)
        .map_err(|e| error(format!("Cannot read base-proof paths: {e}.")))?;
    let has_live_test = diff.files.iter().any(|file| {
        file.status != adlc_signals::Status::Deleted
            && crate::test_data::is_test_or_data(packs, &data, &file.path)
    });
    let mut paths = BTreeSet::new();
    for file in diff.files {
        if let adlc_signals::Status::Renamed { from } = file.status {
            paths.insert(from);
        }
        paths.insert(file.path);
    }
    let paths: Vec<_> = paths.into_iter().collect();
    steps::refuse_unsafe_test_data(packs, &data, &paths)?;
    proof.tests = paths
        .iter()
        .filter(|p| crate::test_data::is_test_or_data(packs, &data, p))
        .cloned()
        .collect();
    let dummy = RunResult {
        exit: Exit::Code(1),
        reported_test_failure: false,
    };
    if proof.tests.is_empty() {
        decide(true, 0, dummy, dummy).accepted()?;
    }
    if !has_live_test {
        return Err(PackError::new(
            "No changed test file still exists at HEAD.",
            "Add or keep a test that fails without the change, commit it, then call done.",
        ));
    }
    let selected = steps::selected_test(ctx.top, &paths)?;
    proof.command = Some(selected.label());
    proof.scope = scrubbed_scope(&selected);
    let commands = selected.commands();
    let mut tree = tree::Tree::new(ctx.top, &proof.base, &proof.head, &proof.tests)?;
    // Check before Run A as well as before overlay: no proof can follow a link.
    tree.validate_tests(&proof.tests)?;
    let mut frozen_paths = proof.tests.clone();
    frozen_paths.extend(steps::config_freeze(ctx));
    frozen_paths.push(ticket_path);
    let frozen = freeze::freeze_with_deletions(ctx.top, &frozen_paths)?;
    let (a, b, kind) = run_ab(ctx, "base-proof", &mut tree, &proof.tests, &commands)?;
    proof.kind = kind;
    if let Some((head, tests)) = head_run {
        let mut tree = tree::Tree::new(ctx.top, head, &proof.head, &tests)?;
        tree.validate_tests(&tests)?;
        let (c1, _, _) = run_in_tree(ctx, "base-proof", &tree, "run-c1", &commands)?;
        if c1.exit != Exit::Code(0) {
            decide_with_head(true, proof.tests.len(), a, b, Some((c1, dummy))).accepted()?;
        }
        tree.verify_tree(&tests, false)?;
        tree.fresh()?;
        tree.overlay(&tests)?;
        let (c2, _, _) = run_in_tree(ctx, "base-proof", &tree, "run-c2", &commands)?;
        tree.verify_tree(&tests, true)?;
        decide_with_head(true, proof.tests.len(), a, b, Some((c1, c2))).accepted()?;
        tree.validate_tests(&tests)?;
        if let (Exit::Code(base), Exit::Code(with_tests)) = (c1.exit, c2.exit) {
            proof.run_c = Some((base, with_tests));
        }
    }
    tree.validate_tests(&proof.tests)?;
    if !freeze::drift(ctx.top, &frozen).is_empty() {
        return Err(
            error("Frozen tests or config changed while base-proof ran.")
                .with_cause("frozen-changed"),
        );
    }
    frozen.save(ctx.top, ctx.run_dir)?;
    proof.run_a = exit_code(a.exit);
    proof.run_b = exit_code(b.exit);
    Ok(proof)
}
fn error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Restore the committed tests and config, remove symlinks from test paths, then call done.",
    )
}
