//! Prove committed tests need the change and requested extra work needs code.
use crate::{
    PackError,
    command::{self, Exit},
    config, manifest,
    steps::{self, Ctx},
    test_record,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

mod deps;
mod files;
mod rename;
mod run_a;
mod tree;
/// A raw export of a base commit with the checkout's installed dependencies.
pub(crate) use tree::{Temp, Tree as BaseExport, resolve as resolve_commit};

#[derive(Clone, Copy, Debug)]
pub struct RunResult {
    pub exit: Exit,
    pub reported_test_failure: bool,
    /// The command failed and its whole output shows no sign that a test runner started.
    pub no_test_ran: bool,
    /// Whether the run reported at least one test, or its output could not prove zero.
    pub ran_tests: bool,
}

/// The proof kind when Run A fails on a red base and Run B fails a test that Run A did not
/// (contract §6, "`base-proof`: a red base").
pub const RED_BASE_KIND: &str = "new-failure-on-red-base";
/// The proof kind for a person-approved behaviour-preserving retroactive change
/// (contract §6, "`base-proof`").
pub const PRESERVED_BEHAVIOUR_KIND: &str = "preserved-behaviour";

/// The failed tests that Run A and Run B name. `None` when a run does not name its failed
/// tests in full, or when Run B stopped at another command than Run A.
#[derive(Clone, Copy, Debug, Default)]
pub struct Named<'a> {
    pub run_a: Option<&'a [String]>,
    pub run_b: Option<&'a [String]>,
    /// When set, the branch failed tests that passed the plain-base guard. The new red-base
    /// rule applies and accepts only these; when `None`, the earlier rule applies.
    pub red_new: Option<&'a [String]>,
}
impl Named<'_> {
    /// Whether Run A names its failed tests, so Run B runs on the red base.
    fn base_named(self) -> bool {
        self.run_a.is_some_and(|a| !a.is_empty())
    }
    /// Whether Run B fails each test that failed in Run A, and also a test that did not. A
    /// runner that stops at its first failed unit reaches no further in Run B than in Run A,
    /// so the other test also ran on the base and passed there.
    fn new_failure(self) -> bool {
        let (Some(a), Some(b)) = (self.run_a, self.run_b) else {
            return false;
        };
        !a.is_empty()
            && a.iter().all(|name| b.contains(name))
            && b.iter().any(|name| !a.contains(name))
    }
    fn red_failure(self) -> bool {
        match self.red_new {
            Some(names) => !names.is_empty(),
            None => self.new_failure(),
        }
    }
}

/// The failed tests that Run C names for its two runs: C1 at the recorded head and C2 with
/// the new tests overlaid.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeadNamed<'a> {
    pub base: Option<&'a [String]>,
    pub with_tests: Option<&'a [String]>,
}
impl HeadNamed<'_> {
    fn named_base(self) -> bool {
        self.base.is_some_and(|names| !names.is_empty())
    }
    fn new_failure(self) -> bool {
        let (Some(base), Some(with_tests)) = (self.base, self.with_tests) else {
            return false;
        };
        !base.is_empty()
            && base.iter().all(|name| with_tests.contains(name))
            && with_tests.iter().any(|name| !base.contains(name))
    }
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
                passes_on_base_next(),
            )
            .with_cause("base-proof-passes-on-base")),
            Self::Refuse("base-proof-no-test-report") => Err(PackError::new(
                "Run A ran no tests, and Run B failed without a reported test failure. That proves nothing about the change.",
                "The base has no runnable control for the new tests. Add a test to an existing test file that the command collects, or keep a changed test file that the base has, then call done.",
            )
            .with_cause("base-proof-no-test-report")),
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
            Self::Refuse("base-proof-no-test-ran") => Err(PackError::new(
                "The test command failed on the base. Its output shows no recognized test run.",
                "Fix the test command, or give it what it needs in an isolated export of the base, such as a Git ref or a tool. Then call done.",
            )
            .with_cause("base-proof-no-test-ran")),
            Self::Refuse("base-proof-passes-at-head") => {
                let mut error = PackError::new(
                    "These new tests already pass, so they prove nothing about the extra work.",
                    "The approved spec marks extra work `Not built yet:`. Make a test for that work fail until `build` writes the code, then call done.",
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
            Self::Refuse("base-proof-repair-red-at-head") => {
                let mut error = PackError::new(
                    "The repair tests fail at HEAD, so they do not check what the commits do.",
                    "Make each repair test check the commits' behavior; base-proof writes only tests. If the commits are wrong, call done with `reason`.",
                );
                error.kind = crate::ErrorKind::Refusal("base-proof-repair-red-at-head");
                Err(error)
            }
            Self::Refuse(_) => Err(PackError::new(
                "The base proof timed out or was stopped by a signal; this is not proof.",
                "Fix the test command or reduce its runtime, then call done.",
            )),
        }
    }
}

/// What Run A ran, for the zero-test proof rule (contract §6, "`base-proof`: outcomes").
#[derive(Clone, Copy, Debug)]
pub struct ZeroTest {
    /// Whether Run A ran at least one test. Unknown output counts as ran.
    pub ran_tests: bool,
    /// A build-only Run B on the overlay failed where a build-only Run A passed.
    pub build_differs: bool,
}
impl Default for ZeroTest {
    fn default() -> Self {
        Self {
            ran_tests: true,
            build_differs: false,
        }
    }
}

/// Run C compares the saved head alone with the requested tests overlaid.
#[allow(clippy::too_many_arguments)]
pub fn decide_with_head(
    tests_required: bool,
    test_count: usize,
    a: RunResult,
    b: RunResult,
    c: Option<(RunResult, RunResult)>,
    named: Named,
    head_named: HeadNamed,
    zero: ZeroTest,
) -> Decision {
    let decision = decide(tests_required, test_count, a, b, named, zero);
    if !matches!(decision, Decision::Proof(_)) {
        return decision;
    }
    if let Some((base, with_tests)) = c {
        for run in [base, with_tests] {
            match run.exit {
                Exit::TimedOut => return Decision::Refuse("base-proof-timeout"),
                Exit::Signal => return Decision::Refuse("base-proof-signal"),
                Exit::Code(_) => {}
            }
        }
        if base.exit != Exit::Code(0) {
            if !head_named.named_base() {
                return Decision::Refuse("base-proof-red-at-head");
            }
            if with_tests.exit == Exit::Code(0) {
                return Decision::Refuse("base-proof-passes-at-head");
            }
            // A head failure is never proof for a new test. Run C proves the new tests only
            // when C2 fails each head failure and also one more named test.
            if !head_named.new_failure() {
                return Decision::Refuse("base-proof-red-at-head");
            }
            return decision;
        }
        if with_tests.exit == Exit::Code(0) {
            return Decision::Refuse("base-proof-passes-at-head");
        }
    }
    decision
}

/// Pure outcome table, shared with the in-process conformance vectors. On a red base, Run B
/// runs only when Run A names its failed tests (`named`).
pub fn decide(
    tests_required: bool,
    test_count: usize,
    a: RunResult,
    b: RunResult,
    named: Named,
    zero: ZeroTest,
) -> Decision {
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
        // Run B runs on a failed base only when Run A names the tests that failed.
        if index == 0 && a.exit != Exit::Code(0) {
            if a.reported_test_failure && named.base_named() {
                continue;
            }
            return Decision::Refuse(if a.reported_test_failure {
                "base-proof-base-red"
            } else if a.no_test_ran {
                "base-proof-no-test-ran"
            } else {
                "base-proof-command-failed"
            });
        }
    }
    if a.exit != Exit::Code(0) {
        return if b.exit != Exit::Code(0) && named.red_failure() {
            Decision::Proof(RED_BASE_KIND)
        } else {
            Decision::Refuse("base-proof-base-red")
        };
    }
    if b.exit == Exit::Code(0) {
        Decision::Refuse("base-proof-passes-on-base")
    } else if b.reported_test_failure {
        Decision::Proof("test-report")
    } else if !zero.ran_tests && !zero.build_differs {
        Decision::Refuse("base-proof-no-test-report")
    } else {
        Decision::Proof("no-test-report")
    }
}

/// The next action of a pass-on-base refusal: a directed repair of the proof.
fn passes_on_base_next() -> &'static str {
    "Strengthen the existing test in place so that it fails without the change, or otherwise add a test that fails without the change. Each test that you add or strengthen must name the `Done when` line of the approved spec that it checks. Never delete or skip a test. Commit it, then call done."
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
    /// Whether Run A ran at least one test, when Run A ran.
    run_a_tests: Option<bool>,
    /// The control tier that Run A used.
    run_a_control: Option<&'static str>,
    kind: &'static str,
    /// The failed tests of Run A, for a proof on a red base.
    base_failures: Vec<String>,
    /// The failed tests at the head, for work that `build` must repair.
    head_failures: Vec<String>,
    /// The log of the head failure.
    head_failure_log: Option<String>,
    /// The per-file base results and named `Done when` lines, when a test proof ran.
    base_results: Option<Vec<files::FileResult>>,
}
impl Proof {
    pub fn evidence(&self) -> Value {
        let scrub = |s: &str| adlc_evidence::scrub(s, &[]);
        let mut evidence = json!({"schema":"adlc.base-proof/1", "base":self.base, "head":self.head,
            "command":self.command.as_deref().map(scrub),
            "scope":self.scope,
            "testPaths":self.tests.iter().take(200).map(|p| scrub(p)).collect::<Vec<_>>(),
            "testPathCount":self.tests.len(), "runA":self.run_a, "runB":self.run_b,
            "runC":self.run_c.map(|(base, with_tests)| json!({"base":base,"withTests":with_tests})),
            "kind":self.kind});
        if let Some(tests) = self.run_a_tests {
            evidence["runATests"] = json!(tests);
        }
        if let Some(control) = self.run_a_control {
            evidence["runAControl"] = json!(control);
        }
        if self.kind == RED_BASE_KIND {
            evidence["baseFailures"] = self.base_failures.iter().map(|name| scrub(name)).collect();
        }
        if !self.head_failures.is_empty() {
            evidence["headFailures"] = self.head_failures.iter().map(|name| scrub(name)).collect();
            evidence["headFailureLog"] = json!(self.head_failure_log.as_deref().map(scrub));
        }
        if let Some(results) = &self.base_results {
            evidence["baseResults"] = json!(
                results
                    .iter()
                    .take(200)
                    .map(|entry| {
                        let mut value = json!({
                            "path": scrub(&entry.path),
                            "result": entry.result.as_str(),
                        });
                        if !entry.done_when.is_empty() {
                            value["doneWhen"] = json!(entry.done_when);
                        }
                        if let Some(label) = entry.label {
                            value["label"] = json!(label);
                        }
                        if let Some(failure) = entry.run_b_failure {
                            value["runBFailure"] = json!(failure.as_str());
                        }
                        if let Some(rename) = &entry.rename {
                            let mut facts = json!({
                                "from": scrub(&rename.from),
                                "matched": rename.matched,
                            });
                            if let Some(reason) = rename.reason {
                                facts["reason"] = json!(reason);
                            }
                            value["rename"] = facts;
                        }
                        value
                    })
                    .collect::<Vec<_>>()
            );
        }
        evidence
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
    let export = adlc_base::clock::now();
    let mut tree = tree::Tree::new(ctx.top, &base, &head, tests)?;
    record_export_time(ctx, "test-first", "run-a", adlc_base::clock::since(export));
    tree.validate_tests(tests)?;
    let (narrowed, b_mapping) =
        crate::test_targets::for_changed_tests_mapped_at(ctx.top, selected, tests, &base);
    let narrowed_commands = narrowed.commands();
    let b_commands: Vec<String> = narrowed_commands.iter().map(|c| (*c).to_owned()).collect();
    let b_command_files: Vec<files::CommandFiles> = b_mapping
        .iter()
        .map(|entry| files::CommandFiles {
            files: entry.files.clone(),
            narrowed: entry.narrowed,
        })
        .collect();
    let resolved = run_a::resolve(
        ctx.top,
        &tree.path(),
        &tree.base_files(),
        selected,
        tests,
        &base,
        &b_commands,
    )?;
    timing_event(
        ctx,
        "test-first",
        json!({"event":"control", "tier":resolved.control.as_str(), "files":resolved.control_files}),
    );
    let a_commands: Vec<&str> = resolved
        .groups
        .iter()
        .map(|group| group.a.as_str())
        .collect();
    let red_commands: Vec<&str> = resolved
        .groups
        .iter()
        .map(|group| group.red_b.as_str())
        .collect();
    let b_refs: Vec<&str> = b_commands.iter().map(String::as_str).collect();
    let a_command_files: Vec<files::CommandFiles> = resolved
        .groups
        .iter()
        .map(|group| files::CommandFiles {
            files: group.files.clone(),
            narrowed: group.narrowed,
        })
        .collect();
    let runs = run_ab(
        ctx,
        "test-first",
        &mut tree,
        tests,
        AbCommands {
            a: &a_commands,
            b: &b_refs,
            red_b: &red_commands,
            a_mapping: &a_command_files,
            b_mapping: &b_command_files,
            build_only: resolved.control == run_a::Control::BuildOnly,
            cached_a: None,
            selected,
            base_commit: &base,
            renames: &[],
        },
    )?;
    tree.validate_tests(tests)?;
    let mut base_results = runs.base_results;
    fill_done_when(ctx, &mut base_results);
    Ok(Proof {
        base,
        head,
        command: Some(selected.label()),
        scope: scrubbed_scope(selected),
        tests: tests.to_vec(),
        run_a: exit_code(runs.a.exit),
        run_b: exit_code(runs.b.exit),
        run_c: None,
        run_a_tests: Some(runs.a.ran_tests),
        run_a_control: Some(resolved.control.as_str()),
        kind: runs.kind,
        base_failures: if runs.kind == RED_BASE_KIND {
            runs.failed_a.unwrap_or_default()
        } else {
            Vec::new()
        },
        head_failures: Vec::new(),
        head_failure_log: None,
        base_results: Some(base_results),
    })
}

fn exit_code(exit: Exit) -> Option<i32> {
    match exit {
        Exit::Code(code) => Some(code),
        _ => None,
    }
}

/// Append one event to the base-proof timing log of `step`: `output/<step>/timings.jsonl`.
fn timing_event(ctx: &Ctx, step: &str, event: serde_json::Value) {
    let path = ctx.run_dir.join("output").join(step).join("timings.jsonl");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{event}");
    }
}

fn record_command_time(ctx: &Ctx, step: &str, id: &str, took: std::time::Duration) {
    let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
    timing_event(
        ctx,
        step,
        json!({"event":"command", "step":step, "id":id, "ms":ms}),
    );
}

fn record_export_time(ctx: &Ctx, step: &str, id: &str, took: std::time::Duration) {
    let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
    timing_event(
        ctx,
        step,
        json!({"event":"export", "step":step, "id":id, "ms":ms}),
    );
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

/// The text of a command log, and whether ADLC dropped its middle.
struct LogText {
    /// The kept log as text. When ADLC dropped the middle, the cut marker stays between the
    /// kept first and last parts.
    text: String,
    /// Whether ADLC dropped the middle of the output.
    dropped: bool,
}

/// Reads the bytes of a command log. When the part after the cut marker is shorter than
/// `LOG_BYTES`, nothing was dropped: the helper removes the marker line, which also rejoins
/// the line it split. Otherwise the two kept parts stay apart.
fn read_log_text(bytes: &[u8]) -> LogText {
    let marker = format!("\n{}\n", command::LOG_CUT_MARKER);
    let marker = marker.as_bytes();
    if let Some(at) = bytes
        .windows(marker.len())
        .position(|window| window == marker)
    {
        let rest = &bytes[at + marker.len()..];
        if rest.len() < command::LOG_BYTES {
            let mut joined = Vec::with_capacity(at + rest.len());
            joined.extend_from_slice(&bytes[..at]);
            joined.extend_from_slice(rest);
            return LogText {
                text: String::from_utf8_lossy(&joined).into_owned(),
                dropped: false,
            };
        }
        return LogText {
            text: String::from_utf8_lossy(bytes).into_owned(),
            dropped: true,
        };
    }
    LogText {
        text: String::from_utf8_lossy(bytes).into_owned(),
        dropped: false,
    }
}

/// Whether a failed command reported a test failure, for Run A (`base_id` `run-a`) and Run B.
/// The end of the output gives the runner reports that fit in it. A nextest command is also
/// read from the whole log with the parser of [`crate::nextest`], because nextest prints its
/// summary far from the end of the log. For a log whose middle ADLC dropped, a lenient nextest
/// reader reads the kept parts.
fn reads_test_failure(command: &str, tail: &str, whole: Option<&LogText>, base_id: &str) -> bool {
    crate::mutation::test_report::reports_failed_test(tail)
        || (base_id == "run-a" && jest_reports_failed_test(tail))
        || (crate::nextest::is_nextest_run(command)
            && whole.is_some_and(|log| {
                if log.dropped {
                    !crate::nextest::lenient_failed(&log.text).is_empty()
                } else {
                    crate::nextest::parse_output(&log.text)
                        .is_some_and(|report| !report.failed.is_empty())
                }
            }))
}

/// What Run A or Run B reads from the whole log of a command.
#[derive(Debug, PartialEq, Eq)]
pub struct LogRead {
    /// The command reported a test failure.
    pub reported_test_failure: bool,
    /// The failed tests that the whole log names, in order.
    pub failed: Vec<String>,
}

/// Reads the whole `output` of `command` as Run A (`run_id` `run-a`) or Run B reads its log:
/// the report that the last 4 KiB of the output holds, or the whole log of a nextest run.
/// The log is cut the way the command log keeps it: its first `LOG_BYTES`, the cut marker,
/// and its last `LOG_BYTES`.
pub fn read_log(command: &str, output: &str, run_id: &str) -> LogRead {
    let log = read_log_text(&kept_log(output));
    let mut start = output
        .len()
        .saturating_sub(command::Limits::default().tail_bytes);
    while !output.is_char_boundary(start) {
        start += 1;
    }
    LogRead {
        reported_test_failure: reads_test_failure(command, &output[start..], Some(&log), run_id),
        failed: log_names(command, &log),
    }
}

/// The bytes of a command log that the command keeps for `output`: the first `LOG_BYTES`,
/// then the cut marker and the last `LOG_BYTES` when the output is longer.
fn kept_log(output: &str) -> Vec<u8> {
    let bytes = output.as_bytes();
    if bytes.len() <= command::LOG_BYTES {
        return bytes.to_vec();
    }
    let marker = format!("\n{}\n", command::LOG_CUT_MARKER);
    let mut kept = Vec::with_capacity(command::LOG_BYTES * 2 + marker.len());
    kept.extend_from_slice(&bytes[..command::LOG_BYTES]);
    kept.extend_from_slice(marker.as_bytes());
    let rest = &bytes[command::LOG_BYTES..];
    let start = rest.len().saturating_sub(command::LOG_BYTES);
    kept.extend_from_slice(&rest[start..]);
    kept
}

/// The failed tests that `log` names for `command`.
fn log_names(command: &str, log: &LogText) -> Vec<String> {
    if log.dropped && crate::nextest::is_nextest_run(command) {
        let mut names: Vec<String> = Vec::new();
        for failure in crate::nextest::lenient_failed(&log.text) {
            let name = failure.name;
            if !name.is_empty()
                && name.len() <= 512
                && !name.chars().any(|c| c.is_control() || c == '`')
                && !names.contains(&name)
                && names.len() < crate::failed_tests::NAMES_LIMIT
            {
                names.push(name);
            }
        }
        names
    } else {
        crate::failed_tests::names_of(command, &log.text)
    }
}

/// The result of the commands in a tree: the last command that ran, the log id of that
/// command, and every command that ran.
struct TreeRun {
    last: RunResult,
    first_stderr_line: Option<String>,
    last_id: String,
    commands: Vec<files::CommandRun>,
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
    let run = run_in_tree_recorded(ctx, step, tree, id, commands)?;
    Ok((run.last, run.first_stderr_line, run.last_id))
}

fn run_in_tree_recorded(
    ctx: &Ctx,
    step: &str,
    tree: &tree::Tree,
    id: &str,
    commands: &[&str],
) -> Result<TreeRun, PackError> {
    let owned: Vec<String> = commands
        .iter()
        .map(|command| (*command).to_owned())
        .collect();
    let settled = crate::test_overlap::settle(ctx, step, &owned);
    let mut last = None;
    let mut records = Vec::new();
    for (index, command) in commands.iter().enumerate() {
        let remaining = ctx
            .deadline
            .saturating_duration_since(adlc_base::clock::now());
        if let Some(error) =
            crate::test_command_guard::before_command(ctx, &settled, command, remaining)
        {
            return Err(error);
        }
        let run_id = steps::command_id(id, index);
        let (result, first_stderr_line) = run_one_in_tree(ctx, step, tree, id, &run_id, command)?;
        records.push(files::CommandRun {
            index,
            command: (*command).to_owned(),
            exit: result.exit,
            ran_tests: result.ran_tests,
            output: log_output(ctx, step, &run_id),
        });
        let passed = result.exit == Exit::Code(0);
        last = Some((result, first_stderr_line, run_id));
        if !passed {
            break;
        }
    }
    let (last, first_stderr_line, last_id) =
        last.ok_or_else(|| error("No test command was selected."))?;
    Ok(TreeRun {
        last,
        first_stderr_line,
        last_id,
        commands: records,
    })
}

/// Run a test command in the base export, with the packs' build and cache folders outside
/// the export and with Git cut off from the checkout's config and object stores, as
/// base-proof runs it. The second value is the first line of the standard error.
pub(crate) fn run_in_export(
    tree: &tree::Tree,
    command: &str,
    limits: &command::Limits,
    scope: &[(&'static str, std::ffi::OsString)],
) -> Result<(command::Ran, Option<String>), PackError> {
    // `run_test_with_env` applies [`command::ISOLATED_GIT_ENV`] when the run config selects
    // isolated Git config, so the base side gets the same list as the head side.
    let copy_env = tree.copy_env();
    let mut env: Vec<(&str, &std::ffi::OsStr)> = copy_env
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_os_str()))
        .collect();
    env.extend(scope.iter().map(|(key, value)| (*key, value.as_os_str())));
    tree.restore_caches();
    let result = crate::trace::without_tree(|| {
        command::run_test_with_env(
            &tree.path(),
            command,
            limits,
            &env,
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
        )
    });
    tree.stash_caches();
    result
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
    let base = steps::test_scope_base(ctx)?;
    let files = steps::write_test_scope_files(ctx)?;
    let scope = [
        (
            crate::test_results::BASE_ENV,
            std::ffi::OsString::from(base),
        ),
        (crate::test_results::FILES_ENV, files.into_os_string()),
    ];
    let (ran, first_stderr_line) = run_in_export(tree, command, &limits, &scope)?;
    if ran.exit == Exit::TimedOut {
        crate::test_overlap::record_timeout(
            ctx,
            step,
            command,
            id,
            u64::try_from(ran.took.as_millis()).unwrap_or(u64::MAX),
            steps::step_budget(ctx.top, ctx.run_dir),
            limits.timeout,
        );
    }
    crate::setup::fixture_not_run(
        &ran,
        &limits,
        &format!("The test command `{command}` ({id})"),
    )?;
    crate::setup::tests_timed_out(
        &ran,
        &limits,
        &format!("The test command `{command}` ({id})"),
        None,
    )?;
    let output = whole_output(&limits);
    let reported_test_failure = reads_test_failure(command, &ran.tail, output.as_ref(), base_id);
    let no_test_ran = !reported_test_failure
        && matches!(ran.exit, Exit::Code(code) if code != 0)
        && output
            .as_ref()
            .is_some_and(|log| !crate::mutation::test_report::shows_test_run(&log.text));
    let complete = matches!(ran.exit, Exit::Code(_))
        && !ran.late_output
        && ran.stderr.is_some()
        && output.is_some();
    let tests_ran = !matches!(
        crate::related_results::classify(
            steps::selected_runner(command),
            output.as_ref().map_or("", |log| log.text.as_str()),
            complete,
        ),
        crate::related_results::Count::KnownZero
    );
    record_command_time(ctx, step, id, ran.took);
    Ok((
        RunResult {
            exit: ran.exit,
            reported_test_failure,
            no_test_ran,
            ran_tests: tests_ran,
        },
        first_stderr_line,
    ))
}

/// The output of a command from its log, or `None` when the log is missing. A long log keeps
/// its first and last 1 MiB around the cut marker.
fn whole_output(limits: &command::Limits) -> Option<LogText> {
    let bytes = command::read_regular(limits.log.as_ref()?).ok()?;
    Some(read_log_text(&bytes))
}

/// A duration in seconds for a refusal.
fn seconds(duration: std::time::Duration) -> String {
    format!("{:.1}", duration.as_secs_f64())
}

/// The end of the log of command `id` at `step`, at most 64 KiB, for a flaky-pass record.
fn flaky_log(ctx: &Ctx, step: &str, id: &str) -> String {
    let path = steps::log_path(ctx, step, id);
    command::read_regular(&path)
        .map(|bytes| adlc_evidence::flaky_log(&bytes))
        .unwrap_or_default()
}

/// The results of Run A and Run B, with the failed tests that each names in full.
struct Runs {
    a: RunResult,
    b: RunResult,
    kind: &'static str,
    failed_a: Option<Vec<String>>,
    failed_b: Option<Vec<String>>,
    /// The flaky pass that proved the base green, when Run A failed and then passed.
    flaky: Vec<adlc_evidence::FlakyRerun>,
    /// The branch failed tests that passed the plain-base guard on a red base.
    red_new: Option<Vec<String>>,
    /// A build-only Run B failed where a build-only Run A passed, after zero-test Run A.
    build_differs: bool,
    /// The per-file base results of the changed test files.
    base_results: Vec<files::FileResult>,
}
impl Runs {
    fn named(&self) -> Named<'_> {
        Named {
            run_a: self.failed_a.as_deref(),
            run_b: self.failed_b.as_deref(),
            red_new: self.red_new.as_deref(),
        }
    }
}

/// The failed tests that the log of command `id` at `step` names, when the log is whole and
/// names fewer tests than the record keeps (contract §6, "`base-proof`: a red base").
/// The command that reruns only the failed tests `names` of `command`; a nextest command
/// uses the targets of `observed` to build its exact filterset.
fn named_rerun_observed(
    command: &str,
    names: &[String],
    observed: &[adlc_evidence::BaseFailedTest],
) -> Option<String> {
    if crate::nextest::is_nextest_run(command) {
        let tests: Vec<crate::test_targets::FailedTest> = observed
            .iter()
            .filter(|test| !test.target.is_empty())
            .map(|test| crate::test_targets::FailedTest {
                target: test.target.clone(),
                name: test.name.clone(),
            })
            .collect();
        if tests.is_empty() {
            return None;
        }
        return crate::failed_tests::named_rerun_tests(command, &tests);
    }
    crate::failed_tests::named_rerun(command, names)
}

fn named_in_full(ctx: &Ctx, step: &str, id: &str) -> Option<Vec<String>> {
    let path = ctx
        .run_dir
        .join("output")
        .join(step)
        .join(format!("{id}.log"));
    let bytes = command::read_regular(&path).ok()?;
    if bytes.len() >= command::LOG_BYTES {
        return None;
    }
    let names = crate::failed_tests::names(&String::from_utf8_lossy(&bytes));
    (!names.is_empty() && names.len() < crate::failed_tests::NAMES_LIMIT).then_some(names)
}

/// The commands of Run A, of Run B on a green base, and of each Run A group on a red base.
/// With `cached_a`, an earlier try already ran Run A on the same tree and commands and it
/// passed, so it does not run again.
struct AbCommands<'a> {
    a: &'a [&'a str],
    b: &'a [&'a str],
    red_b: &'a [&'a str],
    a_mapping: &'a [files::CommandFiles],
    b_mapping: &'a [files::CommandFiles],
    build_only: bool,
    cached_a: Option<&'a RunCache>,
    selected: &'a config::SelectedTest,
    base_commit: &'a str,
    renames: &'a [rename::Rename],
}

fn run_ab(
    ctx: &Ctx,
    step: &str,
    tree: &mut tree::Tree,
    tests: &[String],
    runs: AbCommands,
) -> Result<Runs, PackError> {
    let AbCommands {
        a: commands,
        b: b_commands,
        red_b,
        a_mapping,
        b_mapping,
        build_only,
        cached_a,
        selected,
        base_commit,
        renames,
    } = runs;
    if let Some(cache) = cached_a
        && let Some(ran_tests) = cache.passed()
    {
        // The export is untouched: no command ran in it. Run B overlays the tests on it.
        tree.overlay(tests)?;
        let b_run = run_in_tree_recorded(ctx, step, tree, "run-b", b_commands)?;
        let b = b_run.last;
        let build_differs = if !ran_tests && b.exit != Exit::Code(0) && !b.reported_test_failure {
            zero_test_build_difference(ctx, step, tree, tests, commands, b_commands)?
        } else {
            false
        };
        tree.verify_tree(tests, true)?;
        let a = RunResult {
            exit: Exit::Code(0),
            reported_test_failure: false,
            no_test_ran: false,
            ran_tests,
        };
        let mut base_results = files::cached(tests, ran_tests, a_mapping);
        let mut failing = files::record_run_b(&mut base_results, &b_run.commands, b_mapping);
        let moved = apply_renames(
            ctx,
            step,
            tree,
            selected,
            base_commit,
            renames,
            &mut base_results,
            &mut failing,
        )?;
        let decision = if !moved.is_empty() && failing.is_empty() {
            Decision::Refuse("base-proof-passes-on-base")
        } else {
            decide(
                true,
                tests.len(),
                a,
                b,
                Named::default(),
                ZeroTest {
                    ran_tests,
                    build_differs,
                },
            )
        };
        if decision == Decision::Refuse("base-proof-passes-on-base") {
            return Err(passes_on_base_error(&base_results, exit_code(a.exit)));
        }
        let kind = decision.accepted()?;
        files::label_not_proof(&mut base_results, &failing);
        return Ok(Runs {
            a,
            b,
            kind,
            failed_a: None,
            failed_b: None,
            flaky: Vec::new(),
            red_new: None,
            build_differs,
            base_results,
        });
    }
    let a_run = run_in_tree_recorded(ctx, step, tree, "run-a", commands)?;
    let mut a = a_run.last;
    let first_stderr_line = a_run.first_stderr_line.clone();
    let a_id = a_run.last_id.clone();
    let a_records = a_run.commands;
    let rename_failed_note = a_records.iter().find_map(|record| {
        if record.exit == Exit::Code(0) {
            return None;
        }
        let covered = a_mapping.get(record.index)?;
        renames.iter().find_map(|rename| {
            covered
                .files
                .iter()
                .any(|file| file == &rename.old_path)
                .then(|| {
                    format!(
                        " Renamed test file `{}` has old path `{}`, which failed on the base (old-path-failed).",
                        rename.new_path, rename.old_path
                    )
                })
        })
    });
    let add_rename_note = |mut error: PackError| -> PackError {
        if let Some(note) = &rename_failed_note {
            error.message.push_str(note);
        }
        error
    };
    if build_only {
        a.ran_tests = false;
    }
    if a.exit == Exit::Code(0)
        && let Some(cache) = cached_a
    {
        cache.record(a.ran_tests);
    }
    let mut failed_a = None;
    let mut flaky = Vec::new();
    let warn_known = known_warn(ctx)?;
    // The command of the Run A group that ran last, which is the one that failed.
    let a_command = commands
        .iter()
        .enumerate()
        .find(|(index, _)| steps::command_id("run-a", *index) == a_id)
        .map_or(commands[0], |(_, command)| *command);
    if a.exit != Exit::Code(0) {
        let decision = decide(
            true,
            tests.len(),
            a,
            a,
            Named::default(),
            ZeroTest::default(),
        );
        let no_test_ran = decision == Decision::Refuse("base-proof-no-test-ran");
        if no_test_ran || decision == Decision::Refuse("base-proof-command-failed") {
            // When tests ran, the test-first base check keeps its existing fallback behavior.
            if step == "test-first" && !no_test_ran {
                return Err(add_rename_note(base_red(
                    ctx,
                    step,
                    &a_id,
                    commands,
                    Decision::Refuse("base-proof-base-red"),
                    false,
                )));
            }
            let mut error = decision.accepted().unwrap_err();
            let path = ctx
                .run_dir
                .join("output")
                .join(step)
                .join(format!("{a_id}.log"));
            let line = first_stderr_line
                .map(|line| ("First error output", line))
                .or_else(|| {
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
            if no_test_ran {
                let shown = path.strip_prefix(ctx.top).unwrap_or(&path);
                error
                    .message
                    .push_str(&format!(" Full output: `{}`.", shown.display()));
            }
            let log = command::read_regular(&path)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default();
            if let Some((reason, next)) = tree.missing_dependencies(a_command, &log)? {
                error.message.push_str(&reason);
                error.next = next;
            }
            return Err(add_rename_note(error));
        }
        let a_log = format!("output/{step}/{a_id}.log");
        let a_path = ctx.run_dir.join(&a_log);
        let a_output = command::read_regular(&a_path)
            .ok()
            .filter(|bytes| bytes.len() < command::LOG_BYTES)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let observed_a = a_output
            .as_deref()
            .map(|output| {
                crate::base_failures::observed_tests(
                    a_command,
                    output,
                    &crate::base_failures::roots(ctx.top),
                )
            })
            .unwrap_or_default();
        let _ = crate::base_failures::record_known(ctx.run_dir, step, &a_log, &observed_a);
        let outside_a = !observed_a.is_empty()
            && observed_a.iter().all(|test| {
                steps::test_outside_change(
                    ctx,
                    tests,
                    &crate::test_targets::FailedTest {
                        target: test.target.clone(),
                        name: test.name.clone(),
                    },
                )
            });
        if decision == Decision::Refuse("base-proof-base-red") {
            failed_a = named_in_full(ctx, step, &a_id);
        }
        if failed_a.is_none() {
            if decision == Decision::Refuse("base-proof-base-red") {
                return Err(add_rename_note(base_red(
                    ctx, step, &a_id, commands, decision, false,
                )));
            }
            if step != "base-proof" {
                decision.accepted()?;
            }
        } else if step == "base-proof" {
            // Before calling the base red, prove a flaky base failure green as `build`
            // proves a flaky pass: rerun the failed tests alone, then the whole command
            // once more.
            if let Some(names) = failed_a.clone()
                && let Some(alone) = named_rerun_observed(a_command, &names, &observed_a)
            {
                let rerun_id = format!("{a_id}-rerun");
                let alone_passed = run_in_tree(ctx, step, tree, &rerun_id, &[alone.as_str()])
                    .is_ok_and(|(result, _, _)| result.exit == Exit::Code(0));
                if alone_passed {
                    let whole = crate::test_targets::cargo_fewer_threads(
                        a_command,
                        crate::test_targets::fewer_test_threads(),
                    );
                    let recorded = crate::command::running::earlier(ctx.run_dir, &whole)
                        .or_else(|| crate::command::running::earlier(ctx.run_dir, a_command))
                        .map(|(ms, _)| std::time::Duration::from_millis(ms));
                    let remaining = ctx
                        .deadline
                        .saturating_duration_since(adlc_base::clock::now());
                    if let Some(recorded) = recorded
                        && remaining < recorded
                    {
                        let mut error = base_red(ctx, step, &a_id, commands, decision, false);
                        error.message.push_str(&format!(
                            " ADLC skipped the whole test command once more (`{whole}`): its last run took {} s, and only {} s of the step budget was left.",
                            seconds(recorded),
                            seconds(remaining)
                        ));
                        return Err(add_rename_note(error));
                    }
                    let full_id = format!("{a_id}-full");
                    let whole_passed = run_in_tree(ctx, step, tree, &full_id, &[whole.as_str()])
                        .is_ok_and(|(result, _, _)| result.exit == Exit::Code(0));
                    if whole_passed {
                        let mut failed = names;
                        failed.sort();
                        failed.dedup();
                        let exit = exit_code(a.exit).unwrap_or(1);
                        flaky.push(adlc_evidence::FlakyRerun {
                            command: a_command.to_owned(),
                            exit,
                            failed,
                            rerun: format!("{alone} && {whole}"),
                            first_log: flaky_log(ctx, step, &a_id),
                            rerun_log: flaky_log(ctx, step, &full_id),
                        });
                        a = RunResult {
                            exit: Exit::Code(0),
                            reported_test_failure: false,
                            no_test_ran: false,
                            ran_tests: true,
                        };
                        failed_a = None;
                    }
                }
            }
        } else if !warn_known || !outside_a {
            // The exported base check at `test-first` refuses a red base unless every failed
            // base test is outside the change and the setting warns.
            return Err(add_rename_note(base_red(
                ctx, step, &a_id, commands, decision, false,
            )));
        }
    }
    let new_red_rule = failed_a.is_some() && warn_known && {
        let a_log = format!("output/{step}/{a_id}.log");
        let a_command = commands
            .iter()
            .enumerate()
            .find(|(index, _)| steps::command_id("run-a", *index) == a_id)
            .map_or(commands[0], |(_, command)| *command);
        let a_output = command::read_regular(&ctx.run_dir.join(&a_log))
            .ok()
            .filter(|bytes| bytes.len() < command::LOG_BYTES)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        a_output.is_some_and(|output| {
            let observed = crate::base_failures::observed_tests(
                a_command,
                &output,
                &crate::base_failures::roots(ctx.top),
            );
            !observed.is_empty()
                && observed.iter().all(|test| {
                    steps::test_outside_change(
                        ctx,
                        tests,
                        &crate::test_targets::FailedTest {
                            target: test.target.clone(),
                            name: test.name.clone(),
                        },
                    )
                })
        })
    };
    tree.verify_tree(tests, false)?;
    let export = adlc_base::clock::now();
    tree.fresh()?;
    record_export_time(ctx, step, "run-b", adlc_base::clock::since(export));
    tree.overlay(tests)?;
    // On a red base, each Run B command runs the tests of its Run A group and the changed
    // tests that the group stands for. Otherwise Run B runs the narrowed HEAD commands.
    let b_runs = if failed_a.is_some() {
        red_b
    } else {
        b_commands
    };
    let b_run = run_in_tree_recorded(ctx, step, tree, "run-b", b_runs)?;
    let b = b_run.last;
    let b_id = b_run.last_id.clone();
    let b_records = b_run.commands;
    let build_differs = if failed_a.is_none()
        && a.exit == Exit::Code(0)
        && !a.ran_tests
        && b.exit != Exit::Code(0)
        && !b.reported_test_failure
    {
        zero_test_build_difference(ctx, step, tree, tests, commands, b_commands)?
    } else {
        false
    };
    tree.verify_tree(tests, true)?;
    // Run A's names cover only the command where it stopped.
    let failed_b = (failed_a.is_some() && b_id.strip_prefix("run-b") == a_id.strip_prefix("run-a"))
        .then(|| named_in_full(ctx, step, &b_id))
        .flatten();
    let mut red_new = None;
    if failed_a.is_some() && new_red_rule {
        let b_command = b_runs
            .iter()
            .enumerate()
            .find(|(index, _)| steps::command_id("run-b", *index) == b_id)
            .map_or(b_runs[0], |(_, command)| *command);
        let b_log = format!("output/{step}/{b_id}.log");
        let b_output = command::read_regular(&ctx.run_dir.join(&b_log))
            .ok()
            .filter(|bytes| bytes.len() < command::LOG_BYTES)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let observed_b = b_output
            .as_deref()
            .map(|output| {
                crate::base_failures::observed_tests(
                    b_command,
                    output,
                    &crate::base_failures::roots(ctx.top),
                )
            })
            .unwrap_or_default();
        let branch: Vec<crate::test_targets::FailedTest> = observed_b
            .iter()
            .filter(|test| {
                steps::changed_test_kind(
                    ctx,
                    tests,
                    &crate::test_targets::FailedTest {
                        target: test.target.clone(),
                        name: test.name.clone(),
                    },
                )
                .1 && crate::base_failures::known_failure(ctx.run_dir, &test.target, &test.name)
                    .is_none()
            })
            .map(|test| crate::test_targets::FailedTest {
                target: test.target.clone(),
                name: test.name.clone(),
            })
            .collect();
        if !branch.is_empty() {
            let export = adlc_base::clock::now();
            tree.fresh()?;
            record_export_time(ctx, step, "run-b-guard", adlc_base::clock::since(export));
            let guard = guard_branch_tests(
                ctx,
                step,
                tree,
                b_command,
                &branch,
                failed_a.as_deref().unwrap_or_default(),
                tests,
            );
            tree.verify_tree(tests, false)?;
            if guard {
                let mut names: Vec<String> = branch.iter().map(|test| test.name.clone()).collect();
                names.sort();
                names.dedup();
                red_new = Some(names);
            }
        }
    }
    let mut base_results = files::attribute(tests, &a_records, a_mapping);
    let mut b_failing = if failed_a.is_none() {
        files::record_run_b(&mut base_results, &b_records, b_mapping)
    } else {
        BTreeSet::new()
    };
    let moved = if failed_a.is_none() {
        apply_renames(
            ctx,
            step,
            tree,
            selected,
            base_commit,
            renames,
            &mut base_results,
            &mut b_failing,
        )?
    } else {
        BTreeSet::new()
    };
    let mut runs = Runs {
        a,
        b,
        kind: "",
        failed_a,
        failed_b,
        flaky,
        red_new,
        build_differs,
        base_results: Vec::new(),
    };
    let decision = if !moved.is_empty() && b_failing.is_empty() {
        Decision::Refuse("base-proof-passes-on-base")
    } else {
        decide(
            true,
            tests.len(),
            a,
            b,
            runs.named(),
            ZeroTest {
                ran_tests: a.ran_tests,
                build_differs,
            },
        )
    };
    if decision == Decision::Refuse("base-proof-base-red") {
        return Err(add_rename_note(base_red(
            ctx, step, &a_id, commands, decision, true,
        )));
    }
    if decision == Decision::Refuse("base-proof-no-test-report") {
        let mut error = decision.accepted().unwrap_err();
        let paths = tests
            .iter()
            .map(|path| format!("`{path}`"))
            .collect::<Vec<_>>()
            .join(", ");
        error.message.push_str(&format!(" Changed tests: {paths}."));
        error.next = format!(
            "The base has no runnable control for {paths}. Add a test to an existing test file that the command collects, or keep a changed test file that the base has, then call done."
        );
        return Err(error);
    }
    if decision == Decision::Refuse("base-proof-passes-on-base") {
        return Err(passes_on_base_error(&base_results, exit_code(a.exit)));
    }
    let kind = decision.accepted()?;
    files::label_not_proof(&mut base_results, &b_failing);
    runs.kind = kind;
    runs.base_results = base_results;
    Ok(runs)
}

/// Record the rename facts of renamed test files that Run B failed by a build or load
/// failure, try each old path on the base, and mark a pure move whose old path passes as
/// not proof (contract §6, "`base-proof`": Renamed test files). Returns the new paths that
/// stopped counting as proof.
#[allow(clippy::too_many_arguments)]
fn apply_renames(
    ctx: &Ctx,
    step: &str,
    tree: &mut tree::Tree,
    selected: &config::SelectedTest,
    base_commit: &str,
    renames: &[rename::Rename],
    results: &mut [files::FileResult],
    failing: &mut BTreeSet<String>,
) -> Result<BTreeSet<String>, PackError> {
    use std::collections::BTreeMap;
    if renames.is_empty() {
        return Ok(BTreeSet::new());
    }
    let by_new: BTreeMap<&str, &rename::Rename> = renames
        .iter()
        .map(|entry| (entry.new_path.as_str(), entry))
        .collect();
    let mut candidates: Vec<(usize, &rename::Rename)> = Vec::new();
    for (index, entry) in results.iter_mut().enumerate() {
        if entry.run_b_failure != Some(files::RunBFailure::BuildFailure) {
            continue;
        }
        let Some(rename) = by_new.get(entry.path.as_str()) else {
            continue;
        };
        entry.rename = Some(files::RenameFacts {
            from: rename.old_path.clone(),
            matched: rename.matched,
            reason: None,
        });
        candidates.push((index, rename));
    }
    if candidates.is_empty() {
        return Ok(BTreeSet::new());
    }
    let runnable: Vec<(usize, &rename::Rename)> = candidates
        .iter()
        .filter(|(_, rename)| rename.tests > 0)
        .copied()
        .collect();
    for (index, _) in &candidates {
        if results[*index]
            .rename
            .as_ref()
            .is_some_and(|facts| facts.reason.is_none())
            && !runnable.iter().any(|(at, _)| at == index)
            && let Some(facts) = results[*index].rename.as_mut()
        {
            facts.reason = Some("no-tests-matched");
        }
    }
    if runnable.is_empty() {
        return Ok(BTreeSet::new());
    }
    let export = adlc_base::clock::now();
    tree.fresh()?;
    record_export_time(ctx, step, "run-a-move", adlc_base::clock::since(export));
    let mut moved = BTreeSet::new();
    for (position, (index, rename)) in runnable.into_iter().enumerate() {
        let old_tests = vec![rename.old_path.clone()];
        // Resolve the old path against the base tree, where the old file exists, with the
        // runner forms and control rules of Run A.
        let base_root = tree.path();
        let base_files = tree.base_files();
        let resolved = run_a::resolve(
            &base_root,
            &base_root,
            &base_files,
            selected,
            &old_tests,
            base_commit,
            &[],
        )?;
        let set_reason = |results: &mut [files::FileResult], reason: &'static str| {
            if let Some(facts) = results[index].rename.as_mut() {
                facts.reason = Some(reason);
            }
        };
        if resolved.groups.is_empty() {
            set_reason(results, "old-path-unrunnable");
            continue;
        }
        let known_not_narrowed = resolved.groups.iter().any(|group| {
            !group.narrowed
                && steps::selected_runner(&group.a) != crate::related_results::Runner::Other
        });
        if known_not_narrowed {
            set_reason(results, "old-path-unrunnable");
            continue;
        }
        let commands: Vec<&str> = resolved
            .groups
            .iter()
            .map(|group| group.a.as_str())
            .collect();
        let mapping: Vec<files::CommandFiles> = resolved
            .groups
            .iter()
            .map(|group| files::CommandFiles {
                files: group.files.clone(),
                narrowed: group.narrowed,
            })
            .collect();
        let id = format!("run-a-move-{}", position + 1);
        let run = run_in_tree_recorded(ctx, step, tree, &id, &commands)?;
        let old_results = files::attribute(&old_tests, &run.commands, &mapping);
        let status = old_results[0].result;
        let narrowed = resolved.groups.iter().any(|group| group.narrowed);
        let exit = run.last.exit;
        let passed = exit == Exit::Code(0)
            && run.last.ran_tests
            && (!narrowed || status == files::BaseFileStatus::Passes);
        if !passed {
            let reason = if matches!(exit, Exit::Code(code) if code != 0) {
                "old-path-failed"
            } else {
                "old-path-unrunnable"
            };
            set_reason(results, reason);
            continue;
        }
        if rename.matched == rename.tests {
            results[index].result = files::BaseFileStatus::Passes;
            results[index].label = Some(files::MOVED_NOT_PROOF);
            failing.remove(&rename.new_path);
            moved.insert(rename.new_path.clone());
        }
    }
    tree.verify_tree(&[], false)?;
    Ok(moved)
}

/// The pass-on-base refusal with the per-file base results and the directed repair next.
fn passes_on_base_error(results: &[files::FileResult], exit: Option<i32>) -> PackError {
    let listing = results
        .iter()
        .map(|entry| {
            let detail = match entry.result {
                files::BaseFileStatus::Passes => entry.label.unwrap_or(files::NOT_PROOF),
                files::BaseFileStatus::Fails => "fails on base",
                files::BaseFileStatus::Unknown => "unknown",
            };
            format!("`{}`: {detail}", entry.path)
        })
        .collect::<Vec<_>>()
        .join("; ");
    let command = exit.map_or_else(
        || "no exit code".to_owned(),
        |code| format!("exit code {code}"),
    );
    PackError::new(
        format!(
            "The tests pass on the base, so they prove nothing. Run A result: {command}. Changed tests: {listing}."
        ),
        passes_on_base_next(),
    )
    .with_cause("base-proof-passes-on-base")
}

/// Run build-only commands of the same Rust packages on the overlay and on the base. A
/// `no-test-report` proof after zero-test Run A needs the overlay build to fail where the
/// base build passes.
fn zero_test_build_difference(
    ctx: &Ctx,
    step: &str,
    tree: &mut tree::Tree,
    tests: &[String],
    a_commands: &[&str],
    b_commands: &[&str],
) -> Result<bool, PackError> {
    let build = |commands: &[&str]| -> Option<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for command in commands {
            let command = run_a::build_only(command)?;
            if !out.contains(&command) {
                out.push(command);
            }
        }
        (!out.is_empty()).then_some(out)
    };
    let (Some(a_build), Some(b_build)) = (build(a_commands), build(b_commands)) else {
        return Ok(false);
    };
    let overlay_refs: Vec<&str> = b_build.iter().map(String::as_str).collect();
    let (overlay, _, _) = run_in_tree(ctx, step, tree, "run-b-build", &overlay_refs)?;
    if overlay.exit == Exit::Code(0) {
        return Ok(false);
    }
    let export = adlc_base::clock::now();
    tree.fresh()?;
    record_export_time(ctx, step, "run-a-build", adlc_base::clock::since(export));
    let base_refs: Vec<&str> = a_build.iter().map(String::as_str).collect();
    let (base, _, _) = run_in_tree(ctx, step, tree, "run-a-build", &base_refs)?;
    let base_passed = base.exit == Exit::Code(0);
    tree.overlay(tests)?;
    Ok(base_passed)
}

/// The setting that lets a run go on past a known base failure warns by default; `ask`
/// keeps the earlier behaviour.
fn known_warn(ctx: &Ctx) -> Result<bool, PackError> {
    Ok(!matches!(
        crate::config::test_on_failure(ctx.top, crate::config::At::Run(ctx.run_dir))?,
        crate::config::OnFailureSetting::Ask
    ))
}

/// Guard the new red-base rule against a runner that stops at its first failed target. Runs
/// the branch failed tests alone on the plain base and requires them to pass or not exist
/// there.
fn guard_branch_tests(
    ctx: &Ctx,
    step: &str,
    tree: &tree::Tree,
    command: &str,
    branch: &[crate::test_targets::FailedTest],
    failed_a: &[String],
    tests: &[String],
) -> bool {
    let passes_or_missing =
        |id: &str, result: &Result<(RunResult, Option<String>, String), PackError>| {
            result.as_ref().is_ok_and(|(ran, _, _)| {
                ran.exit == Exit::Code(0) || {
                    let output = command::read_regular(
                        &ctx.run_dir
                            .join("output")
                            .join(step)
                            .join(format!("{id}.log")),
                    )
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_default();
                    crate::failed_tests::names(&output).is_empty()
                        && (output.contains("no test target named")
                            || output.contains("no bin target named")
                            || output.contains("no example target named")
                            || output.contains("no bench target named"))
                }
            })
        };
    if let Some(alone) = crate::failed_tests::named_rerun_tests(command, branch) {
        let result = run_in_tree(ctx, step, tree, "run-b-guard", &[alone.as_str()]);
        return passes_or_missing("run-b-guard", &result);
    }
    let mut any = false;
    for (index, test) in branch.iter().enumerate() {
        if let Some(alone) =
            crate::failed_tests::named_rerun_tests(command, std::slice::from_ref(test))
        {
            any = true;
            let id = format!("run-b-guard-{}", index + 1);
            let result = run_in_tree(ctx, step, tree, &id, &[alone.as_str()]);
            if !passes_or_missing(&id, &result) {
                return false;
            }
        }
    }
    if any {
        return true;
    }
    // A runner that cannot rerun named tests: the branch failure was neither a failed test
    // of Run A nor in a test file that the base has.
    !tests.iter().any(|path| tree.has_base(path))
        && branch
            .iter()
            .all(|test| !failed_a.iter().any(|name| name == &test.name))
}

/// The refusal when Run A failed with a reported test failure. It names the failed tests of
/// the base run and its full log, and saves them as the failed tests of `step` (contract §6,
/// "`base-proof`: outcomes").
fn base_red(
    ctx: &Ctx,
    step: &str,
    a_id: &str,
    commands: &[&str],
    decision: Decision,
    ran_b: bool,
) -> PackError {
    let mut error = match decision.accepted() {
        Err(error) => error,
        Ok(_) => return error("The base run failed, but ADLC read it as proof."),
    };
    let path = ctx
        .run_dir
        .join("output")
        .join(step)
        .join(format!("{a_id}.log"));
    let command = commands
        .iter()
        .enumerate()
        .find(|(index, _)| steps::command_id("run-a", *index) == a_id)
        .map_or("the test command", |(_, command)| command);
    let output = command::read_regular(&path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let failed = crate::failed_tests::Failed::of(command, "a failure on the base", &output);
    if !failed.tests.is_empty() {
        let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
            .ok()
            .map(|subject| subject.git_tree);
        crate::failed_tests::save(
            ctx.run_dir,
            step,
            tree.as_deref(),
            std::slice::from_ref(&failed),
        );
        error.message.push_str(&format!(
            " Failed tests on the base: {}.",
            failed
                .tests
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    error
        .message
        .push_str(" No test run at HEAD changes this result.");
    if ran_b {
        error.message.push_str(
            " With the branch's tests, the base did not fail each of these tests and one more named test, so it proves nothing.",
        );
        error.next = "Commit a test that fails without the change and is not one of these, then call done. Or rebase onto a green base and start a new run, or ask the owner to stop this run with the `confirm` action, kind `stop`.".into();
    }
    if path.is_file() {
        let shown = path.strip_prefix(ctx.top).unwrap_or(&path);
        error.message.push_str(&format!(
            " Full output: `{}`.",
            shown.display().to_string().replace('\\', "/")
        ));
    }
    error
}

/// The original unchecked commits must not acquire new non-metadata work after its head.
/// `folder` names the run folder under `.adlc/changes`.
pub fn only_run_metadata_between(
    top: &std::path::Path,
    folder: &str,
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
        .map_err(|e| error(format!("Cannot read retroactive history: {e}.")))
    };
    let ancestor = read(&["merge-base", "--is-ancestor", &base, &head])?;
    if !ancestor.status.success() {
        if ancestor.status.code() == Some(1) {
            return Ok(false);
        }
        return Err(error("Cannot check retroactive history."));
    }
    let history = read(&["rev-list", "--parents", &format!("{base}..{head}")])?;
    if !history.status.success() {
        return Err(error("Cannot read retroactive history."));
    }
    let history = std::str::from_utf8(&history.stdout)
        .map_err(|e| error(format!("Invalid retroactive history: {e}.")))?;
    let prefix = format!(".adlc/changes/{folder}/");
    for line in history.lines() {
        let mut ids = line.split_whitespace();
        let commit = ids
            .next()
            .ok_or_else(|| error("Invalid retroactive history."))?;
        let parents: Vec<_> = ids.collect();
        let Some(&first_parent) = parents.first() else {
            return Ok(false);
        };
        let valid = adlc_evidence::object_id;
        if !valid(commit) || !parents.iter().all(|parent| valid(parent)) {
            return Err(error("Invalid retroactive commit in history."));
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
                    return Err(error("Cannot check retroactive merge history."));
                }
            }
        }
        let diff = adlc_signals::diff_between(top, parent, commit).map_err(|e| {
            error(format!(
                "Cannot read paths after the retroactive head: {e}."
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

/// The planned repair tests that are missing at HEAD or changed in the wrong range.
/// `head_regular_tests` are the planned `Test:` paths that are regular files at HEAD.
pub fn repair_missing(
    repair_tests: &[String],
    repair_edits: &[String],
    head_regular_tests: &[String],
    changed_in_range: &[String],
    changed_after_head: &[String],
) -> Vec<String> {
    let head_regular: BTreeSet<&str> = head_regular_tests.iter().map(String::as_str).collect();
    let range: BTreeSet<&str> = changed_in_range.iter().map(String::as_str).collect();
    let after: BTreeSet<&str> = changed_after_head.iter().map(String::as_str).collect();
    let mut missing = BTreeSet::new();
    for path in repair_tests {
        if !head_regular.contains(path.as_str()) || !range.contains(path.as_str()) {
            missing.insert(path.clone());
        }
    }
    for path in repair_edits {
        if !after.contains(path.as_str()) {
            missing.insert(path.clone());
        }
    }
    missing.into_iter().collect()
}

/// Whether ADLC runs the changed test paths at HEAD when Run C does not apply.
pub fn repair_head_run(head_run: bool, changed_after_head: &[String]) -> bool {
    !head_run && !changed_after_head.is_empty()
}

/// Whether the repair tests at HEAD refuse the proof.
pub fn repair_red_at_head(
    head_run: bool,
    changed_after_head: &[String],
    head_failed: bool,
) -> bool {
    repair_head_run(head_run, changed_after_head) && head_failed
}

fn repair_missing_error(missing: &[String]) -> PackError {
    let paths = missing
        .iter()
        .map(|path| format!("`{path}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut error = PackError::new(
        format!("The planned repair tests are missing or not changed: {paths}."),
        "Write and commit the planned repair tests, then call done.",
    );
    error.kind = crate::ErrorKind::Refusal("base-proof-repair-missing");
    error
}

fn paths_of(files: &[adlc_signals::FileChange]) -> Vec<String> {
    let mut paths = BTreeSet::new();
    for file in files {
        if let adlc_signals::Status::Renamed { from } = &file.status {
            paths.insert(from.clone());
        }
        paths.insert(file.path.clone());
    }
    paths.into_iter().collect()
}

fn diff_files(
    top: &std::path::Path,
    from: &str,
    to: &str,
) -> Result<Vec<adlc_signals::FileChange>, PackError> {
    adlc_signals::diff_between(top, from, to)
        .map(|diff| diff.files)
        .map_err(|e| error(format!("Cannot read base-proof paths: {e}.")))
}

/// The path of command `id` at `step`, shown from the checkout root.
fn shown_log(ctx: &Ctx, step: &str, id: &str) -> String {
    let path = steps::log_path(ctx, step, id);
    let shown = path.strip_prefix(ctx.top).unwrap_or(&path);
    shown.display().to_string().replace('\\', "/")
}

/// The command of `commands` that ran under `id` for `base_id`.
fn command_for(commands: &[&str], base_id: &str, id: &str) -> String {
    commands
        .iter()
        .enumerate()
        .find(|(index, _)| steps::command_id(base_id, *index) == id)
        .map_or_else(
            || commands.first().copied().unwrap_or_default().to_owned(),
            |(_, c)| (*c).to_owned(),
        )
}

/// The command output from its log, or empty when the log is missing or cut.
fn log_output(ctx: &Ctx, step: &str, id: &str) -> String {
    let path = steps::log_path(ctx, step, id);
    command::read_regular(&path)
        .ok()
        .filter(|bytes| bytes.len() < command::LOG_BYTES)
        .map_or_else(String::new, |bytes| {
            String::from_utf8_lossy(&bytes).into_owned()
        })
}

/// The refusal `base-proof-red-at-head` when the pack named the head failures and Run C
/// did not prove the new tests. The head failures are recorded, so the builder fixes them.
fn red_at_head_named_error(names: &[String], log: &str) -> PackError {
    let names = names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut error = PackError::new(
        format!(
            "The commits' own tests fail at their head, so a new test's failure cannot be told apart from theirs. Head failures: {names}. Log: `{log}`."
        ),
        "Make each new test fail on its own, apart from the head failures, commit, then call done. The head failures are recorded and step `build` must fix them.",
    );
    error.kind = crate::ErrorKind::Refusal("base-proof-red-at-head");
    error
}

/// ADLC supplies its checked merge-base and the same context as test-first.
///
/// A base run that gives no proof for one of the causes of [`crate::base_note::CAUSES`] leaves
/// a note (contract §6, "`base-proof`: a failed base run goes on"). The run that follows an
/// accepted note, after `build`, leaves no new note: ADLC flags its failure instead.
pub fn check(ctx: &Ctx, base: &str) -> Result<Proof, PackError> {
    let again = crate::base_note::accepted(ctx.run_dir).is_some();
    if !again {
        crate::base_note::clear(ctx.run_dir);
    }
    let result = check_once(ctx, base);
    if !again
        && let Err(error) = &result
        && let Some(cause) = error.cause.filter(|cause| crate::base_note::covers(cause))
    {
        note_failure(ctx, cause);
    }
    result
}

/// Saves the note of the failed base run that the trace of this request holds, and records
/// its failed tests as the head failures that `build` must make pass.
fn note_failure(ctx: &Ctx, cause: &str) {
    let dir = ctx.run_dir.join("output").join("base-proof");
    let failed = crate::trace::failed_runs()
        .into_iter()
        .find(|run| run.log.as_ref().is_some_and(|log| log.starts_with(&dir)));
    let command = failed.as_ref().map_or("", |run| run.command.as_str());
    let exit = match (&failed, cause) {
        (_, "base-proof-timeout") => "a timeout".to_owned(),
        (_, "base-proof-signal") => "a signal".to_owned(),
        (Some(run), _) => steps::exit_text(run.exit),
        (None, _) => "a failure".to_owned(),
    };
    let log_path = failed.as_ref().and_then(|run| run.log.clone());
    let log = log_path
        .as_ref()
        .and_then(|path| path.strip_prefix(ctx.run_dir).ok())
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let output = log_path
        .as_ref()
        .and_then(|path| command::read_regular(path).ok())
        .map(|bytes| read_log_text(&bytes));
    let tests = if cause == "base-proof-base-red" || cause == "base-proof-command-failed" {
        output
            .as_ref()
            .map_or_else(Vec::new, |log| log_names(command, log))
    } else {
        Vec::new()
    };
    crate::base_note::save(
        ctx.run_dir,
        &crate::base_note::Failure {
            cause,
            command,
            exit: &exit,
            log: &log,
            tests: &tests,
        },
    );
    if let Ok(head) = tree::resolve(ctx.top, "HEAD") {
        crate::head_failures::save(
            ctx.run_dir,
            &head,
            command,
            &exit,
            &tests,
            output.as_ref().map_or("", |log| log.text.as_str()),
            &log,
        );
    }
}

fn check_once(ctx: &Ctx, base: &str) -> Result<Proof, PackError> {
    test_record::verify_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
    let ticket_path = format!(".adlc/changes/{}/ticket.json", ctx.folder);
    let ticket =
        adlc_ticket::ticket::load(&ctx.top.join(&ticket_path), ctx.run).map_err(steps::problems)?;
    steps::clear_flaky(ctx.run_dir)?;
    crate::head_failures::clear(ctx.run_dir)?;
    let packs = manifest::builtin()?;
    config::static_checks(ctx.top, config::At::Run(ctx.run_dir), packs)?;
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
        run_a_tests: None,
        run_a_control: None,
        kind: "no-tests-required",
        base_failures: Vec::new(),
        head_failures: Vec::new(),
        head_failure_log: None,
        base_results: None,
    };
    // base-proof may write a file with an inline test module, but only inside its modules.
    if let Some(work) = ctx
        .retroactive
        .as_ref()
        .filter(|work| !work.head.is_empty())
    {
        let files = crate::changes::changed_files_in(ctx.top, ctx.run_dir, &work.head)?;
        steps::module_tests(ctx, "base-proof", Some(&work.head), &files)?;
    }
    let head_run = if let Some(work) = &ctx.retroactive {
        if work.intent_source == "request" && work.extra_work {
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
        && let Some(work) = &ctx.retroactive
        && adlc_signals::config_only_between(ctx.top, &proof.base, &work.head, ctx.folder)
            .map_err(|e| error(format!("Cannot check existing config changes: {e}.")))?
        && adlc_signals::config_only_between(ctx.top, &proof.base, &proof.head, ctx.folder)
            .map_err(|e| error(format!("Cannot check current config changes: {e}.")))?
        && only_run_metadata_between(ctx.top, ctx.folder, &work.head, &proof.head)?
    {
        steps::config_only(ctx, &proof.head)?;
        proof.kind = "config-only-no-test";
        return Ok(proof);
    }
    if head_run.is_none()
        && ctx.tests_required
        && ctx
            .retroactive
            .as_ref()
            .is_some_and(|work| work.preserved_behaviour)
    {
        let diff = adlc_signals::diff_between(ctx.top, &proof.base, &proof.head)
            .map_err(|e| error(format!("Cannot read base-proof paths: {e}.")))?;
        let mut paths = BTreeSet::new();
        for file in diff.files {
            if let adlc_signals::Status::Renamed { from } = file.status {
                paths.insert(from);
            }
            paths.insert(file.path);
        }
        let paths: Vec<String> = paths.into_iter().collect();
        steps::refuse_unsafe_test_data(packs, &data, &paths, false)?;
        proof.tests = paths
            .iter()
            .filter(|p| crate::test_data::is_test_or_data(packs, &data, p))
            .cloned()
            .collect();
        let selected = steps::selected_test(ctx.top, ctx.run_dir, &[])?;
        proof.command = Some(selected.label());
        proof.scope = scrubbed_scope(&selected);
        let commands: Vec<String> = selected.commands().into_iter().map(str::to_owned).collect();
        let export = adlc_base::clock::now();
        let tree = tree::Tree::new(ctx.top, &proof.base, &proof.head, &[])?;
        record_export_time(ctx, "base-proof", "run-a", adlc_base::clock::since(export));
        let frozen = test_record::freeze_with_deletions(ctx.top, &[])?;
        let resolved = run_a::resolve(
            ctx.top,
            &tree.path(),
            &tree.base_files(),
            &selected,
            &[],
            &proof.base,
            &[],
        )?;
        let a_commands: Vec<&str> = resolved
            .groups
            .iter()
            .map(|group| group.a.as_str())
            .collect();
        if a_commands.is_empty() && commands.is_empty() {
            return Err(error(
                "No test command was selected for the preserved-behaviour proof.",
            ));
        }
        let (a, _, _) = run_in_tree(ctx, "base-proof", &tree, "run-a", &a_commands)?;
        match a.exit {
            Exit::TimedOut => {
                return Err(Decision::Refuse("base-proof-timeout")
                    .accepted()
                    .unwrap_err());
            }
            Exit::Signal => {
                return Err(Decision::Refuse("base-proof-signal")
                    .accepted()
                    .unwrap_err());
            }
            Exit::Code(0) => {}
            Exit::Code(_) if a.reported_test_failure => {
                return Err(Decision::Refuse("base-proof-base-red")
                    .accepted()
                    .unwrap_err());
            }
            Exit::Code(_) if a.no_test_ran => {
                return Err(Decision::Refuse("base-proof-no-test-ran")
                    .accepted()
                    .unwrap_err());
            }
            Exit::Code(_) => {
                return Err(Decision::Refuse("base-proof-command-failed")
                    .accepted()
                    .unwrap_err());
            }
        }
        frozen.unchanged(ctx.top, "base-proof")?;
        test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
        proof.kind = PRESERVED_BEHAVIOUR_KIND;
        proof.run_a = exit_code(a.exit);
        proof.run_a_tests = Some(a.ran_tests);
        proof.run_a_control = Some(resolved.control.as_str());
        return Ok(proof);
    }
    if head_run.is_none() && !ctx.tests_required && ticket["tests"]["required"] == false {
        steps::without_tests(ctx, &ticket)?;
        return Ok(proof);
    }
    let mut after_head_tests: Vec<String> = Vec::new();
    if let Some(work) = &ctx.retroactive {
        let after_files = if work.head == proof.head {
            Vec::new()
        } else {
            diff_files(ctx.top, &work.head, &proof.head)?
        };
        let after_paths = paths_of(&after_files);
        if !work.repair_tests.is_empty() || !work.repair_edits.is_empty() {
            let range_paths = paths_of(&diff_files(ctx.top, &proof.base, &proof.head)?);
            let head_paths: Vec<&str> = work.repair_tests.iter().map(String::as_str).collect();
            let head_files = crate::changes::BaseFiles::read(ctx.top, &proof.head, &head_paths)?;
            let head_regular: Vec<String> = work
                .repair_tests
                .iter()
                .filter(|path| head_files.is_file(path))
                .cloned()
                .collect();
            let missing = repair_missing(
                &work.repair_tests,
                &work.repair_edits,
                &head_regular,
                &range_paths,
                &after_paths,
            );
            if !missing.is_empty() {
                return Err(repair_missing_error(&missing));
            }
        }
        if head_run.is_none() {
            after_head_tests = after_files
                .iter()
                .filter(|file| file.status != adlc_signals::Status::Deleted)
                .map(|file| file.path.clone())
                .filter(|path| crate::test_data::is_test_or_data(packs, &data, path))
                .collect();
        }
    }
    let diff = adlc_signals::diff_between_renames(ctx.top, &proof.base, &proof.head)
        .map_err(|e| error(format!("Cannot read base-proof paths: {e}.")))?;
    let has_live_test = diff.files.iter().any(|file| {
        file.status != adlc_signals::Status::Deleted
            && crate::test_data::is_test_or_data(packs, &data, &file.path)
    });
    let mut paths = BTreeSet::new();
    for file in &diff.files {
        if let adlc_signals::Status::Renamed { from } = &file.status {
            paths.insert(from.clone());
        }
        paths.insert(file.path.clone());
    }
    let paths: Vec<_> = paths.into_iter().collect();
    steps::refuse_unsafe_test_data(packs, &data, &paths, false)?;
    proof.tests = paths
        .iter()
        .filter(|p| crate::test_data::is_test_or_data(packs, &data, p))
        .cloned()
        .collect();
    let dummy = RunResult {
        exit: Exit::Code(1),
        reported_test_failure: false,
        no_test_ran: false,
        ran_tests: true,
    };
    if proof.tests.is_empty() {
        decide(true, 0, dummy, dummy, Named::default(), ZeroTest::default()).accepted()?;
    }
    if !has_live_test {
        return Err(PackError::new(
            "No changed test file still exists at HEAD.",
            "Dispatch the builder with the repair brief to write a repair test, commit it, then call done.",
        ));
    }
    let selected = steps::selected_test(ctx.top, ctx.run_dir, &paths)?;
    proof.command = Some(selected.label());
    proof.scope = scrubbed_scope(&selected);
    let commands = selected.commands();
    let command_texts: Vec<String> = commands
        .iter()
        .map(|command| (*command).to_owned())
        .collect();
    let settled = crate::test_overlap::settle(ctx, "base-proof", &command_texts);
    for command in &commands {
        let remaining = ctx
            .deadline
            .saturating_duration_since(adlc_base::clock::now());
        if let Some(error) =
            crate::test_command_guard::before_command(ctx, &settled, command, remaining)
        {
            return Err(error);
        }
    }
    // A test file that no selected command collects cannot prove anything. Refuse before
    // any export, and name the command, the file and the log.
    let collects = collect_globs(packs, &commands);
    let uncollected = uncollected_tests(packs, &commands, &proof.tests);
    if let Some(file) = uncollected.first() {
        let log = write_collect_log(ctx, &commands, &collects, std::slice::from_ref(file));
        let globs = if collects.is_empty() {
            String::new()
        } else {
            format!(
                " It collects files that match {}.",
                collects
                    .iter()
                    .map(|glob| format!("`{glob}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        return Err(PackError::new(
            format!(
                "The selected test command `{}` does not collect the changed test file `{file}`.{} Log: {log}.",
                commands.join("` and `"),
                globs
            ),
            "Move the test into a file that the command collects, such as the existing test file of that runner, or add a Check that runs it. Commit, then call done.",
        ));
    }
    // Before the slow proof runs, try the new tests alone at HEAD. When they already pass,
    // the outcome is the same refusal in seconds instead of four full runs.
    let run_c = head_run.is_some();
    let mut recorded_head_failure: Option<(Vec<String>, String)> = None;
    if let Some((_, head_tests)) = &head_run {
        let narrowed =
            crate::test_targets::for_changed_tests_at(ctx.top, &selected, head_tests, &proof.base);
        let narrowed_commands = narrowed.commands();
        if all_narrowed(&commands, &narrowed_commands) {
            let narrowed_owned: Vec<String> = narrowed_commands
                .iter()
                .map(|command| (*command).to_owned())
                .collect();
            let settled = crate::test_overlap::settle(ctx, "base-proof", &narrowed_owned);
            let mut passed = true;
            for (index, command) in narrowed_commands.iter().enumerate() {
                let remaining = ctx
                    .deadline
                    .saturating_duration_since(adlc_base::clock::now());
                if let Some(error) =
                    crate::test_command_guard::before_command(ctx, &settled, command, remaining)
                {
                    return Err(error);
                }
                let id = steps::command_id("head-precheck", index);
                let limits = steps::limits(ctx, "base-proof", &id)?;
                let ran =
                    crate::trace::without_tree(|| steps::run_scoped_test(ctx, command, &limits))?;
                if ran.exit != Exit::Code(0) {
                    passed = false;
                    break;
                }
            }
            if passed {
                Decision::Refuse("base-proof-passes-at-head").accepted()?;
            }
        }
    } else if repair_head_run(run_c, &after_head_tests) {
        let narrowed = crate::test_targets::for_changed_tests_at(
            ctx.top,
            &selected,
            &after_head_tests,
            &proof.base,
        );
        let narrowed_commands = narrowed.commands();
        if all_narrowed(&commands, &narrowed_commands) {
            let narrowed_owned: Vec<String> = narrowed_commands
                .iter()
                .map(|command| (*command).to_owned())
                .collect();
            let settled = crate::test_overlap::settle(ctx, "base-proof", &narrowed_owned);
            let mut failure: Option<(String, String, Exit)> = None;
            for (index, command) in narrowed_commands.iter().enumerate() {
                let remaining = ctx
                    .deadline
                    .saturating_duration_since(adlc_base::clock::now());
                if let Some(error) =
                    crate::test_command_guard::before_command(ctx, &settled, command, remaining)
                {
                    return Err(error);
                }
                let id = steps::command_id("head-precheck", index);
                let limits = steps::limits(ctx, "base-proof", &id)?;
                let ran =
                    crate::trace::without_tree(|| steps::run_scoped_test(ctx, command, &limits))?;
                if ran.exit != Exit::Code(0) {
                    failure = Some((id, (*command).to_owned(), ran.exit));
                    break;
                }
            }
            let failed = failure.is_some();
            if repair_red_at_head(run_c, &after_head_tests, failed) {
                if let Some((id, command, exit)) = &failure {
                    let named = matches!(exit, Exit::Code(code) if *code != 0)
                        .then(|| named_in_full(ctx, "base-proof", id))
                        .flatten();
                    if let Some(names) = named {
                        let output = log_output(ctx, "base-proof", id);
                        let log = shown_log(ctx, "base-proof", id);
                        crate::head_failures::save(
                            ctx.run_dir,
                            &proof.head,
                            command,
                            &steps::exit_text(*exit),
                            &names,
                            &output,
                            &log,
                        );
                        recorded_head_failure = Some((names, log));
                    } else {
                        Decision::Refuse("base-proof-repair-red-at-head").accepted()?;
                    }
                } else {
                    Decision::Refuse("base-proof-repair-red-at-head").accepted()?;
                }
            }
        }
    }
    // Run B and Run C2 roll the changed test files over the tree. The test command runs
    // only those files when the runner can narrow to them. A deleted or renamed-away path
    // is absent at HEAD and cannot be a Run B target.
    let head_live: BTreeSet<String> = diff
        .files
        .iter()
        .filter(|file| file.status != adlc_signals::Status::Deleted)
        .map(|file| file.path.clone())
        .collect();
    let head_tests: Vec<String> = proof
        .tests
        .iter()
        .filter(|path| head_live.contains(*path))
        .cloned()
        .collect();
    let (narrowed, b_mapping) = crate::test_targets::for_changed_tests_mapped_at(
        ctx.top,
        &selected,
        &head_tests,
        &proof.base,
    );
    let narrowed_commands = narrowed.commands();
    let b_commands: Vec<String> = narrowed_commands.iter().map(|c| (*c).to_owned()).collect();
    let b_command_files: Vec<files::CommandFiles> = b_mapping
        .iter()
        .map(|entry| files::CommandFiles {
            files: entry.files.clone(),
            narrowed: entry.narrowed,
        })
        .collect();
    let export = adlc_base::clock::now();
    let mut tree = tree::Tree::new(ctx.top, &proof.base, &proof.head, &proof.tests)?;
    record_export_time(ctx, "base-proof", "run-a", adlc_base::clock::since(export));
    let renames = rename::collect(&diff, packs, &data, &tree.base_files());
    // Check before Run A as well as before overlay: no proof can follow a link.
    tree.validate_tests(&proof.tests)?;
    // A command that edits the tests it runs cannot prove them.
    let frozen = test_record::freeze_with_deletions(ctx.top, &proof.tests)?;
    let resolved = run_a::resolve(
        ctx.top,
        &tree.path(),
        &tree.base_files(),
        &selected,
        &proof.tests,
        &proof.base,
        &b_commands,
    )?;
    timing_event(
        ctx,
        "base-proof",
        json!({"event":"control", "tier":resolved.control.as_str(), "files":resolved.control_files}),
    );
    let a_commands: Vec<&str> = resolved
        .groups
        .iter()
        .map(|group| group.a.as_str())
        .collect();
    let red_commands: Vec<&str> = resolved
        .groups
        .iter()
        .map(|group| group.red_b.as_str())
        .collect();
    let b_refs: Vec<&str> = b_commands.iter().map(String::as_str).collect();
    let cache_a = RunCache::new(
        ctx,
        "run-a",
        &proof.base,
        &a_commands,
        resolved.control.as_str(),
    )?;
    let a_command_files: Vec<files::CommandFiles> = resolved
        .groups
        .iter()
        .map(|group| files::CommandFiles {
            files: group.files.clone(),
            narrowed: group.narrowed,
        })
        .collect();
    let runs = run_ab(
        ctx,
        "base-proof",
        &mut tree,
        &proof.tests,
        AbCommands {
            a: &a_commands,
            b: &b_refs,
            red_b: &red_commands,
            a_mapping: &a_command_files,
            b_mapping: &b_command_files,
            build_only: resolved.control == run_a::Control::BuildOnly,
            cached_a: Some(&cache_a),
            selected: &selected,
            base_commit: &proof.base,
            renames: &renames,
        },
    )?;
    let (a, b) = (runs.a, runs.b);
    proof.kind = runs.kind;
    proof.run_a_tests = Some(a.ran_tests);
    proof.run_a_control = Some(resolved.control.as_str());
    let c1_red_b: Vec<String>;
    if let Some((head, tests)) = head_run {
        let head_commit = tree::resolve(ctx.top, head)?;
        let export = adlc_base::clock::now();
        let mut tree = tree::Tree::new(ctx.top, &head_commit, &proof.head, &tests)?;
        record_export_time(ctx, "base-proof", "run-c1", adlc_base::clock::since(export));
        tree.validate_tests(&tests)?;
        // C1 resolves its commands against the recorded head tree, as Run A does at the base.
        let c1_head =
            crate::test_targets::for_changed_tests_at(ctx.top, &selected, &tests, &head_commit);
        let c1_b: Vec<String> = c1_head.commands().iter().map(|c| (*c).to_owned()).collect();
        let c1_resolved = run_a::resolve(
            ctx.top,
            &tree.path(),
            &tree.base_files(),
            &selected,
            &tests,
            &head_commit,
            &c1_b,
        )?;
        timing_event(
            ctx,
            "base-proof",
            json!({"event":"control", "tier":c1_resolved.control.as_str(), "files":c1_resolved.control_files, "run":"run-c1"}),
        );
        let c1_commands: Vec<&str> = c1_resolved
            .groups
            .iter()
            .map(|group| group.a.as_str())
            .collect();
        c1_red_b = c1_resolved
            .groups
            .iter()
            .map(|group| group.red_b.clone())
            .collect();
        let cache_c1 = RunCache::new(
            ctx,
            "run-c1",
            &head_commit,
            &c1_commands,
            c1_resolved.control.as_str(),
        )?;
        let c1 = if let Some(ran_tests) = cache_c1.passed() {
            RunResult {
                exit: Exit::Code(0),
                reported_test_failure: false,
                no_test_ran: false,
                ran_tests,
            }
        } else {
            let (mut c1, _, c1_id) = run_in_tree(ctx, "base-proof", &tree, "run-c1", &c1_commands)?;
            if c1_resolved.control == run_a::Control::BuildOnly {
                c1.ran_tests = false;
            }
            if c1.exit != Exit::Code(0) {
                let named = named_in_full(ctx, "base-proof", &c1_id);
                if let Some(names) = named {
                    let command = command_for(&c1_commands, "run-c1", &c1_id);
                    let output = log_output(ctx, "base-proof", &c1_id);
                    let log = shown_log(ctx, "base-proof", &c1_id);
                    crate::head_failures::save(
                        ctx.run_dir,
                        &head_commit,
                        &command,
                        &steps::exit_text(c1.exit),
                        &names,
                        &output,
                        &log,
                    );
                    recorded_head_failure = Some((names, log));
                } else {
                    decide_with_head(
                        true,
                        proof.tests.len(),
                        a,
                        b,
                        Some((c1, dummy)),
                        runs.named(),
                        HeadNamed::default(),
                        ZeroTest {
                            ran_tests: a.ran_tests,
                            build_differs: runs.build_differs,
                        },
                    )
                    .accepted()?;
                }
            }
            if c1.exit == Exit::Code(0) {
                cache_c1.record(c1.ran_tests);
            }
            tree.verify_tree(&tests, false)?;
            let export = adlc_base::clock::now();
            tree.fresh()?;
            record_export_time(ctx, "base-proof", "run-c2", adlc_base::clock::since(export));
            c1
        };
        tree.overlay(&tests)?;
        // On a red head, C2 runs the tests of the commits as well as the new tests, as Run B
        // does on a red base, so the names can be compared.
        let c_commands: Vec<String> = if recorded_head_failure.is_some() && !c1_red_b.is_empty() {
            c1_red_b
                .iter()
                .map(|command| {
                    crate::base_failures::no_fail_fast(command).unwrap_or_else(|| command.clone())
                })
                .collect()
        } else {
            let c2_paths: &[String] = if recorded_head_failure.is_some() {
                &proof.tests
            } else {
                &tests
            };
            let narrowed_c = crate::test_targets::for_changed_tests_at(
                ctx.top,
                &selected,
                c2_paths,
                &proof.base,
            );
            narrowed_c
                .commands()
                .into_iter()
                .map(|command| {
                    if recorded_head_failure.is_some() {
                        crate::base_failures::no_fail_fast(command)
                            .unwrap_or_else(|| command.to_owned())
                    } else {
                        command.to_owned()
                    }
                })
                .collect()
        };
        let c_refs: Vec<&str> = c_commands.iter().map(String::as_str).collect();
        let (c2, _, c2_id) = run_in_tree(ctx, "base-proof", &tree, "run-c2", &c_refs)?;
        tree.verify_tree(&tests, true)?;
        let c2_named = (c2.exit != Exit::Code(0))
            .then(|| named_in_full(ctx, "base-proof", &c2_id))
            .flatten();
        let head_named = HeadNamed {
            base: recorded_head_failure
                .as_ref()
                .map(|(names, _)| names.as_slice()),
            with_tests: c2_named.as_deref(),
        };
        if let Err(error) = decide_with_head(
            true,
            proof.tests.len(),
            a,
            b,
            Some((c1, c2)),
            runs.named(),
            head_named,
            ZeroTest {
                ran_tests: a.ran_tests,
                build_differs: runs.build_differs,
            },
        )
        .accepted()
        {
            if let Some((names, log)) = &recorded_head_failure
                && error.code() == "base-proof-red-at-head"
            {
                return Err(red_at_head_named_error(names, log));
            }
            return Err(error);
        }
        tree.validate_tests(&tests)?;
        if let (Exit::Code(base), Exit::Code(with_tests)) = (c1.exit, c2.exit) {
            proof.run_c = Some((base, with_tests));
        }
    }
    tree.validate_tests(&proof.tests)?;
    frozen.unchanged(ctx.top, "base-proof")?;
    if !runs.flaky.is_empty() {
        steps::save_flaky(ctx, "base-proof", runs.flaky.clone())?;
    }
    test_record::lock_ticket(ctx.top, ctx.folder, ctx.run_dir)?;
    proof.run_a = exit_code(a.exit);
    proof.run_b = exit_code(b.exit);
    if proof.kind == RED_BASE_KIND {
        proof.base_failures = runs.failed_a.unwrap_or_default();
    }
    if let Some((named, log)) = recorded_head_failure
        .or_else(|| crate::head_failures::summary(ctx.run_dir).map(|(_, names, log)| (names, log)))
    {
        proof.head_failures = named;
        proof.head_failure_log = Some(log);
    }
    let mut base_results = runs.base_results;
    fill_done_when(ctx, &mut base_results);
    proof.base_results = Some(base_results);
    Ok(proof)
}

/// Record the `Done when` line numbers that the changed test files name in comments.
fn fill_done_when(ctx: &Ctx, results: &mut [files::FileResult]) {
    let spec_path = ctx
        .top
        .join(".adlc")
        .join("changes")
        .join(ctx.folder)
        .join("spec.md");
    let count = std::fs::read_to_string(spec_path)
        .ok()
        .and_then(|text| adlc_ticket::spec::parse(&text).ok())
        .map(|spec| spec.done_when().len())
        .unwrap_or(0);
    if count == 0 {
        return;
    }
    for entry in results {
        let path = ctx.top.join(&entry.path);
        let regular = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file());
        if regular
            && let Ok(bytes) = std::fs::read(&path)
            && let Ok(text) = String::from_utf8(bytes)
        {
            entry.done_when = files::named_done_when(&text, count);
        }
    }
}
/// Whether every narrowed command changed from the configured commands, including when one
/// command split into several.
fn all_narrowed(configured: &[&str], narrowed: &[&str]) -> bool {
    narrowed.iter().all(|command| !configured.contains(command))
}

/// The passing runs of an earlier try of `base-proof`, kept under the run's output. A run
/// that passed on the same tree with the same commands passes again, so a retry does not
/// run it. Only a pass is kept: a failure always runs again (contract §6, "`base-proof`").
pub(crate) struct RunCache {
    path: std::path::PathBuf,
    key: String,
}
impl RunCache {
    pub(crate) fn new(
        ctx: &Ctx,
        id: &str,
        commit: &str,
        commands: &[&str],
        control: &str,
    ) -> Result<Self, PackError> {
        let tree = tree::tree_of(ctx.top, commit)?;
        let key = adlc_evidence::sha256(
            json!(["base-proof-run-v2", id, tree, commands, control])
                .to_string()
                .as_bytes(),
        );
        Ok(Self {
            path: ctx
                .run_dir
                .join("output")
                .join("base-proof")
                .join("passed-runs.json"),
            key,
        })
    }
    fn entries(&self) -> Vec<Value> {
        std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(&bytes).ok())
            .unwrap_or_default()
    }
    pub(crate) fn passed(&self) -> Option<bool> {
        self.entries().iter().find_map(|entry| {
            if entry.as_str() == Some(self.key.as_str()) {
                return Some(true);
            }
            (entry["key"] == self.key).then(|| entry["ranTests"].as_bool().unwrap_or(true))
        })
    }
    /// Keeps the pass. A cache that cannot be written only costs a rerun later.
    pub(crate) fn record(&self, ran_tests: bool) {
        let mut entries = self.entries();
        if entries
            .iter()
            .any(|entry| entry.as_str() == Some(self.key.as_str()) || entry["key"] == self.key)
        {
            return;
        }
        entries.push(json!({"key": self.key, "ranTests": ran_tests}));
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&self.path, json!(entries).to_string());
    }
}

/// The file globs that the selected commands collect, by the runner forms of `packs`. A
/// command whose runner form the pack does not know adds no glob: ADLC cannot tell what
/// it collects.
fn collect_globs(packs: &[manifest::Pack], commands: &[&str]) -> Vec<String> {
    let mut globs: Vec<String> = Vec::new();
    for command in commands {
        let words = command::words(command);
        for pack in packs {
            for form in &pack.test.runners.forms {
                if form.files.is_empty()
                    || form.words.is_empty()
                    || !form
                        .words
                        .iter()
                        .all(|word| words.iter().any(|part| part == word))
                {
                    continue;
                }
                for glob in &form.files {
                    if !globs.contains(glob) {
                        globs.push(glob.clone());
                    }
                }
            }
        }
    }
    globs
}

/// The collected files and log of the proof command, for the `base-proof` packet. `None`
/// when no test file changed yet or the test command cannot be selected.
pub struct ProofCommand {
    pub commands: Vec<String>,
    pub collects: Vec<String>,
    pub log: String,
}

/// The selected proof command and collected file globs for `top` and `run_dir`.
pub fn proof_command(top: &std::path::Path, run_dir: &std::path::Path) -> Option<ProofCommand> {
    proof_command_for(top, run_dir, &[])
}

/// [`proof_command`] that also selects from `extra` planned paths, such as repair tests that
/// are not committed yet.
pub fn proof_command_for(
    top: &std::path::Path,
    run_dir: &std::path::Path,
    extra: &[String],
) -> Option<ProofCommand> {
    let packs = manifest::builtin().ok()?;
    let base = crate::changes::base(run_dir).ok()?;
    let diff = adlc_signals::diff_between(top, &base, "HEAD").ok()?;
    let mut paths = BTreeSet::new();
    for file in diff.files {
        if let adlc_signals::Status::Renamed { from } = file.status {
            paths.insert(from);
        }
        paths.insert(file.path);
    }
    for path in extra {
        paths.insert(path.clone());
    }
    let paths: Vec<String> = paths.into_iter().collect();
    let selected = steps::selected_test(top, run_dir, &paths).ok()?;
    let commands: Vec<String> = selected.commands().into_iter().map(str::to_owned).collect();
    let refs: Vec<&str> = commands.iter().map(String::as_str).collect();
    Some(ProofCommand {
        collects: collect_globs(packs, &refs),
        commands,
        log: "output/base-proof/collect.log".into(),
    })
}

/// Writes the collection log and returns its path for a refusal or a packet.
fn write_collect_log(
    ctx: &Ctx,
    commands: &[&str],
    collects: &[String],
    files: &[String],
) -> String {
    let path = steps::log_path(ctx, "base-proof", "collect");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = format!(
        "Selected test commands: {}\nCollected file globs: {}\nNot collected: {}\n",
        commands.join(", "),
        if collects.is_empty() {
            "(unknown)".into()
        } else {
            collects.join(", ")
        },
        files.join(", ")
    );
    let _ = std::fs::write(&path, text);
    path.to_string_lossy().into_owned()
}

/// The changed test files that none of the selected commands collects. A command whose
/// runner form the pack does not know is skipped: ADLC cannot tell what it collects.
fn uncollected_tests(packs: &[manifest::Pack], commands: &[&str], tests: &[String]) -> Vec<String> {
    let mut files: Vec<Vec<String>> = Vec::new();
    for command in commands {
        let words = command::words(command);
        let mut found = false;
        for pack in packs {
            for form in &pack.test.runners.forms {
                if form.files.is_empty()
                    || form.words.is_empty()
                    || !form
                        .words
                        .iter()
                        .all(|word| words.iter().any(|part| part == word))
                {
                    continue;
                }
                found = true;
                files.push(form.files.clone());
            }
        }
        // A command whose runner form the pack does not know can collect anything.
        if !found {
            return Vec::new();
        }
    }
    tests
        .iter()
        .filter(|file| packs.iter().any(|pack| pack.is_test(file)))
        .filter(|file| {
            !files
                .iter()
                .any(|globs| adlc_paths::glob::any_match(globs, file))
        })
        .cloned()
        .collect()
}

fn error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Restore the committed tests and config, remove symlinks from test paths, then call done.",
    )
}
