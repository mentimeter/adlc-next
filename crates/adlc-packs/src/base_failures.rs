//! Test failures that fail the same way on the run base (contract §6, "Tests that fail the
//! same way on the run base").
//!
//! ADLC verifies a failed test command on an export of the run base, cheapest evidence
//! first: it reruns only the failed tests on the base, then, when the budget allows, runs
//! `--no-fail-fast` once more on the checked tree to complete the report. A failure is
//! verified only when both runs give a complete report and every failed test of the tree
//! fails on the base with the same target, name and failure lines. Any doubt keeps the usual
//! failure path. The record never makes a check pass.
use crate::{
    PackError,
    base_proof::{self, BaseExport},
    changes,
    command::{self, Exit, Ran},
    steps::Ctx,
    test_targets,
};
use adlc_evidence::{
    BaseFailedTest, BaseFailureCommand, BaseFailures, KnownBaseFailure, KnownBaseFailureCommand,
    KnownBaseFailures,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Duration};

/// The record of the last check whose failures ADLC verified on the run base.
pub const FILE: &str = "base-test-failures.json";
/// The base verdict of the last failed `build` or `static-checks` check.
pub const VERDICT_FILE: &str = "base-verdict.json";
/// The schema of [`VERDICT_FILE`].
pub const VERDICT_SCHEMA: &str = "adlc.base-verdict/1";
/// The record of the tests that ADLC saw fail on the exact run base in this run.
pub const KNOWN_FILE: &str = "known-base-failures.json";
/// The record of a checked step that passed with known base failures, for its statement
/// evidence. The file name is kept for compatibility with earlier runs.
pub const KNOWN_STATEMENT_FILE: &str = "known-base-failures-build.json";
const KNOWN_SCHEMA: &str = "adlc.known-base-failures/1";

/// One test that failed on the exact run base in a step of this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownObservation {
    pub target: String,
    pub name: String,
    pub step: String,
    pub log: String,
    pub lines: Vec<String>,
}

fn plain_field(text: &str) -> bool {
    !text.is_empty() && text.len() <= 512 && !text.chars().any(|c| c.is_control() || c == '`')
}

/// The tests that `output` of `command` names on the run base, with normalized failure
/// lines where the output gives them. `None` when the output names no test.
pub fn observed_tests(command: &str, output: &str, roots: &[String]) -> Vec<BaseFailedTest> {
    if let Some(mut tests) = report(command, output, roots) {
        tests.sort();
        tests.dedup_by(|a, b| a.target == b.target && a.name == b.name);
        return tests;
    }
    let mut tests: Vec<BaseFailedTest> = Vec::new();
    if crate::nextest::is_nextest_run(command) {
        if let Some(report) = crate::nextest::parse_output(output) {
            for failure in report.failed {
                if !plain_field(&failure.test.name) {
                    continue;
                }
                let lines = crate::static_base::failure_lines(&failure.output, roots);
                if !tests.iter().any(|known| {
                    known.target == failure.test.target && known.name == failure.test.name
                }) {
                    tests.push(BaseFailedTest {
                        target: failure.test.target,
                        name: failure.test.name,
                        lines,
                    });
                }
            }
        }
    } else if command::is_cargo_command(command)
        && let Some(found) = test_targets::cargo_failed_tests(command, output)
            .or_else(|| test_targets::cargo_identified_failed_tests(command, output))
    {
        let blocks = failure_blocks(command, output);
        for test in &found.tests {
            if !plain_field(&test.name) {
                continue;
            }
            let lines = blocks
                .as_ref()
                .and_then(|blocks| blocks.get(&(test.target.clone(), test.name.clone())))
                .map(|block| {
                    let lines = crate::static_base::failure_lines(&block.join("\n"), roots);
                    if lines.is_empty() { Vec::new() } else { lines }
                })
                .unwrap_or_default();
            if !tests
                .iter()
                .any(|known| known.target == test.target && known.name == test.name)
            {
                tests.push(BaseFailedTest {
                    target: test.target.clone(),
                    name: test.name.clone(),
                    lines,
                });
            }
        }
    }
    if tests.is_empty() && !crate::nextest::is_nextest_run(command) {
        let mut names = crate::failed_tests::names_of(command, output);
        if names.is_empty() {
            names = crate::failed_tests::names(output);
        }
        for name in names {
            if plain_field(&name) && !tests.iter().any(|known| known.name == name) {
                tests.push(BaseFailedTest {
                    target: String::new(),
                    name,
                    lines: Vec::new(),
                });
            }
        }
    }
    tests.sort_by(|a, b| (&a.target, &a.name).cmp(&(&b.target, &b.name)));
    tests
}

fn read_known(run_dir: &Path) -> Vec<KnownObservation> {
    let base = changes::base(run_dir).ok();
    let Some(value) = std::fs::read(run_dir.join(KNOWN_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return Vec::new();
    };
    if value["schema"] != KNOWN_SCHEMA || value["base"].as_str() != base.as_deref() {
        return Vec::new();
    }
    let Some(items) = value["failures"].as_array() else {
        return Vec::new();
    };
    let mut observations = Vec::new();
    for item in items {
        let (Some(target), Some(name), Some(step), Some(log)) = (
            item["target"].as_str(),
            item["name"].as_str(),
            item["step"].as_str(),
            item["log"].as_str(),
        ) else {
            return Vec::new();
        };
        if !plain_field(name)
            || !matches!(
                step,
                "base-proof" | "test-first" | "build" | "static-checks"
            )
            || !plain_field(log)
        {
            return Vec::new();
        }
        let Some(lines) = item["lines"].as_array().and_then(|lines| {
            lines
                .iter()
                .map(|line| line.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        }) else {
            return Vec::new();
        };
        observations.push(KnownObservation {
            target: target.to_owned(),
            name: name.to_owned(),
            step: step.to_owned(),
            log: log.to_owned(),
            lines,
        });
    }
    observations
}

/// Add each failed test of a run on the exact run base to the run's known-base-failure
/// record. An earlier failure of the same test stays first, so its step and log stay the
/// source of the known failure.
pub fn record_known(
    run_dir: &Path,
    step: &str,
    log: &str,
    tests: &[BaseFailedTest],
) -> Result<(), PackError> {
    if tests.is_empty() {
        return Ok(());
    }
    let base = changes::base(run_dir)?;
    let mut observations = read_known(run_dir);
    for test in tests {
        if !plain_field(&test.name)
            || test.target.len() > 512
            || test.target.chars().any(char::is_control)
        {
            continue;
        }
        let same = observations.iter().any(|known| {
            known.target == test.target
                && known.name == test.name
                && known.step == step
                && known.log == log
                && known.lines == test.lines
        });
        if !same {
            observations.push(KnownObservation {
                target: test.target.clone(),
                name: test.name.clone(),
                step: step.to_owned(),
                log: log.to_owned(),
                lines: test.lines.clone(),
            });
        }
    }
    let record = json!({
        "schema": KNOWN_SCHEMA,
        "base": base,
        "failures": observations.iter().map(|known| json!({
            "target": known.target,
            "name": known.name,
            "step": known.step,
            "log": known.log,
            "lines": known.lines,
        })).collect::<Vec<_>>(),
    });
    adlc_evidence::write_atomic(&run_dir.join(KNOWN_FILE), format!("{record}\n").as_bytes())
        .map_err(|e| {
            PackError::new(
                format!("Cannot write {KNOWN_FILE}: {e}."),
                "Make the run folder writable, then call done.",
            )
        })
}

/// The first recorded failure of `target` and `name` on the exact run base, or `None`.
pub fn known_failure(run_dir: &Path, target: &str, name: &str) -> Option<KnownObservation> {
    read_known(run_dir)
        .into_iter()
        .find(|known| known.target == target && known.name == name)
}

/// The observations of the run's known-base-failure record, in record order.
pub fn known_observations(run_dir: &Path) -> Vec<KnownObservation> {
    read_known(run_dir)
}

/// Remove the known-base-failure record, such as at a base move.
pub fn clear_known(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(KNOWN_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove {KNOWN_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

/// What ADLC learned about a failed test command on the run base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseVerdict {
    /// A complete report on both sides failed the same way.
    SameComplete,
    /// No complete report was possible, and the failed tests alone fail the same way.
    SameNarrow,
    /// The base saw the test fail earlier in this run, and passed it or failed with other
    /// lines in this check.
    SeenOnBase,
    /// The base passes every failed test, so the change can cause the failure.
    PassesOnBase,
    /// The base gives another result.
    Differs,
    /// No verdict, with the reason.
    NoVerdict(String),
}

impl BaseVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SameComplete => "same-complete",
            Self::SameNarrow => "same-narrow",
            Self::SeenOnBase => "seen-on-base",
            Self::PassesOnBase => "passes-on-base",
            Self::Differs => "differs",
            Self::NoVerdict(_) => "no-verdict",
        }
    }
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::NoVerdict(reason) => Some(reason),
            _ => None,
        }
    }
}

/// The base verdict of one failed `build` or `static-checks` test command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictRecord {
    pub command: String,
    pub verdict: BaseVerdict,
    pub tests: Vec<String>,
}

impl VerdictRecord {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "command": self.command,
            "verdict": self.verdict.as_str(),
            "reason": self.verdict.reason(),
            "tests": self.tests,
        })
    }
}
/// The trace cause of a `build` or `static-checks` check that failed only in verified base
/// failures. The run records a passing statement with the record and goes on.
pub const BUILD_CAUSE: &str = "test-failed-on-base";
/// The trace cause of a review test rerun that failed only in verified base failures.
pub const REVIEW_CAUSE: &str = "review-test-failed-on-base";
/// The trace cause of a mutation baseline that failed only in the verified base failures of
/// the build of the same tree. Mutation is then incomplete.
pub const MUTATION_CAUSE: &str = "mutation-baseline-failed-on-base";

/// The folders that an output can name for the folder that the command ran from.
pub(crate) fn roots(dir: &Path) -> Vec<String> {
    let mut roots = vec![dir.to_string_lossy().into_owned()];
    if let Ok(real) = dir.canonicalize() {
        roots.push(real.to_string_lossy().into_owned());
    }
    roots
}

/// Whether a fail-fast `cargo test` command still ran every test that it selects: it names
/// one package with `-p` and one integration test target with `--test`, and no other target.
fn one_target(command: &str) -> bool {
    selection(command) == Some((1, 1))
}

/// The count of packages and of integration test targets that a `cargo test` command names,
/// or `None` when it names another target or the whole workspace.
fn selection(command: &str) -> Option<(usize, usize)> {
    let words = command::words(command);
    let at = words.iter().position(|word| word == "test")?;
    let (mut packages, mut targets) = (0, 0);
    let mut args = words[at + 1..].iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--" => break,
            "-p" | "--package" => {
                packages += 1;
                args.next();
            }
            "--test" => {
                targets += 1;
                args.next();
            }
            "--workspace" | "--all" | "--lib" | "--bins" | "--bin" | "--tests" | "--examples"
            | "--example" | "--benches" | "--bench" | "--all-targets" | "--doc" => return None,
            arg if arg.starts_with("--test=") => targets += 1,
            arg if arg.starts_with("--package=") || (arg.starts_with("-p") && arg.len() > 2) => {
                packages += 1;
            }
            _ => {}
        }
    }
    Some((packages, targets))
}

/// The output of each failed test, `---- <name> stdout ----` up to the next block or list,
/// matched 1-to-1 in target run order with Cargo's `to rerun pass` lines.
///
/// `stdout` (libtest blocks and `test result: FAILED`) and `stderr` (`to rerun pass` lines)
/// are captured on separate streams and may arrive interleaved, all-`stdout`-then-`stderr`,
/// or `stderr`-before-`stdout`. Collecting each stream's per-target sequence in order and
/// zipping them at the end handles every stream interleaving while rejecting mismatched
/// counts or duplicate `(target, name)` keys.
fn failure_blocks(command: &str, output: &str) -> Option<BTreeMap<(String, String), Vec<String>>> {
    if crate::nextest::is_nextest_run(command)
        && let Some(blocks) = crate::nextest::failure_outputs(output)
    {
        return Some(
            blocks
                .into_iter()
                .map(|(key, text)| (key, text.lines().map(str::to_owned).collect()))
                .collect(),
        );
    }
    let mut failed_target_blocks: Vec<Vec<(String, Vec<String>)>> = Vec::new();
    let mut rerun_targets: Vec<String> = Vec::new();
    let mut current: Vec<(String, Vec<String>)> = Vec::new();
    let mut open = false;
    for line in output.lines().map(crate::mutation::test_report::strip_csi) {
        let line = line.trim_end();
        if let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|rest| rest.strip_suffix(" stdout ----"))
        {
            current.push((name.to_owned(), Vec::new()));
            open = true;
            continue;
        }
        if let Some(entry) = line
            .strip_prefix("error: test failed, to rerun pass `")
            .and_then(|rest| rest.strip_suffix('`'))
        {
            rerun_targets.push(entry.to_owned());
            open = false;
            continue;
        }
        if line == "failures:" {
            open = false;
            continue;
        }
        if line.starts_with("test result: FAILED") {
            failed_target_blocks.push(std::mem::take(&mut current));
            open = false;
            continue;
        }
        if line.starts_with("test result:") {
            current.clear();
            open = false;
            continue;
        }
        if line.starts_with("running ") && !open {
            // Only clear blocks of an unfinished target; never discard already-completed
            // failed targets whose `to rerun pass` line on stderr has not arrived yet.
            current.clear();
            continue;
        }
        if open && let Some((_, lines)) = current.last_mut() {
            lines.push(line.to_owned());
        }
    }
    if failed_target_blocks.len() != rerun_targets.len() {
        return None;
    }
    let mut done = BTreeMap::new();
    for (target, blocks) in rerun_targets.into_iter().zip(failed_target_blocks) {
        for (name, lines) in blocks {
            if done.insert((target.clone(), name), lines).is_some() {
                return None;
            }
        }
    }
    Some(done)
}

/// The failed tests of a complete `cargo test` report, with their normalized failure lines,
/// sorted by target and name. `None` when the pack cannot name every failed test, when the
/// whole output does not agree with them, when a fail-fast command can have skipped a
/// target, or when a failed test has no failure output.
///
/// It accepts plain commands (§11.1, "Rerun of failed tests by name") and commands with a
/// target, a name filter or `--`, such as `cargo test --offline -p core --test it`.
pub fn report(command: &str, output: &str, roots: &[String]) -> Option<Vec<BaseFailedTest>> {
    if crate::nextest::is_nextest_run(command) {
        let report = crate::nextest::parse_output(output)?;
        if !report.complete || report.failed.is_empty() {
            return None;
        }
        let mut tests = Vec::new();
        for failure in report.failed {
            let lines = crate::static_base::failure_lines(&failure.output, roots);
            if lines.is_empty() {
                return None;
            }
            tests.push(BaseFailedTest {
                target: failure.test.target,
                name: failure.test.name,
                lines,
            });
        }
        tests.sort();
        return tests
            .windows(2)
            .all(|pair| (&pair[0].target, &pair[0].name) != (&pair[1].target, &pair[1].name))
            .then_some(tests);
    }
    if !command::is_cargo_command(command) {
        return vitest_report(output, roots);
    }
    let found = test_targets::cargo_failed_tests(command, output)
        .or_else(|| test_targets::cargo_identified_failed_tests(command, output))?;
    if !test_targets::identified_output_agrees(output, &found)
        || (found.fail_fast && !one_target(command))
    {
        return None;
    }
    let blocks = failure_blocks(command, output)?;
    let mut tests = Vec::new();
    for test in &found.tests {
        let block = blocks.get(&(test.target.clone(), test.name.clone()))?;
        let lines = crate::static_base::failure_lines(&block.join("\n"), roots);
        if lines.is_empty() {
            return None;
        }
        tests.push(BaseFailedTest {
            target: test.target.clone(),
            name: test.name.clone(),
            lines,
        });
    }
    tests.sort();
    tests
        .windows(2)
        .all(|pair| (&pair[0].target, &pair[0].name) != (&pair[1].target, &pair[1].name))
        .then_some(tests)
}

/// The failed tests of a Vitest report, with their normalized failure lines, sorted by file
/// and name. Each failed test has a failure header `FAIL  <file> > <suite> > <test>`
/// ([`crate::failed_tests::vitest_name`]). Its failure lines run up to the next header, the
/// next `⎯` rule or the summary. The target of a test is its file. `None` when the Vitest
/// summaries count other failed tests, when a test is named twice, or when a failed test has
/// no failure lines.
pub fn vitest_report(output: &str, roots: &[String]) -> Option<Vec<BaseFailedTest>> {
    let mut blocks: Vec<(String, Vec<String>)> = Vec::new();
    let mut open = false;
    for line in crate::steps::strip_colors(output).lines() {
        let line = line.trim_end();
        if let Some(name) = crate::failed_tests::vitest_name(line) {
            blocks.push((name.to_owned(), Vec::new()));
            open = true;
            continue;
        }
        let plain = line.trim_start();
        if plain.starts_with('⎯') || plain.starts_with("Test Files ") || plain.starts_with("Tests ")
        {
            open = false;
            continue;
        }
        if open && let Some((_, lines)) = blocks.last_mut() {
            lines.push(line.to_owned());
        }
    }
    if blocks.is_empty() || crate::failed_tests::vitest_failed_count(output) != Some(blocks.len()) {
        return None;
    }
    let mut tests = Vec::new();
    for (name, block) in blocks {
        let lines = crate::static_base::failure_lines(&block.join("\n"), roots);
        if lines.is_empty() {
            return None;
        }
        let (file, _) = name.split_once(" > ")?;
        tests.push(BaseFailedTest {
            target: file.trim().to_owned(),
            name,
            lines,
        });
    }
    tests.sort();
    tests
        .windows(2)
        .all(|pair| (&pair[0].target, &pair[0].name) != (&pair[1].target, &pair[1].name))
        .then_some(tests)
}

/// `command` with `--no-fail-fast` after its `test` word.
fn insert_no_fail_fast(command: &str) -> Option<String> {
    let words = adlc_ticket::program::words(command).ok()?;
    if words
        .iter()
        .any(|word| !word.assignment_ok && word.text == "--no-fail-fast")
    {
        return None;
    }
    if crate::nextest::is_nextest_run(command) {
        // Insert after the `run` word of `nextest run`.
        let mut start = 0;
        let mut seen_nextest = false;
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        let mut offsets = Vec::new();
        let mut in_quote: Option<char> = None;
        for (index, ch) in command.char_indices() {
            match in_quote {
                Some(quote) if ch == quote => in_quote = None,
                Some(_) => {}
                None if ch == '\'' || ch == '"' => in_quote = Some(ch),
                None if ch.is_whitespace() => {
                    if index > start {
                        offsets.push((start, index));
                    }
                    start = index + ch.len_utf8();
                }
                None => {}
            }
        }
        if start < command.len() {
            offsets.push((start, command.len()));
        }
        for (begin, end) in offsets {
            let word = &command[begin..end];
            if word == "nextest" && !seen_nextest {
                seen_nextest = true;
                continue;
            }
            if seen_nextest && word == "run" {
                pairs.push((begin, end));
                break;
            }
            if !word.starts_with('-') && word != "cargo" && !word.starts_with('+') {
                seen_nextest = false;
            }
        }
        let (_, end) = pairs.first().copied()?;
        return Some(format!(
            "{} --no-fail-fast{}",
            &command[..end],
            &command[end..]
        ));
    }
    // The first `test` word, as a whole word in the text.
    let mut start = 0;
    while let Some(found) = command[start..].find("test") {
        let begin = start + found;
        let end = begin + "test".len();
        let before = command[..begin].chars().next_back();
        let after = command[end..].chars().next();
        if before.is_some_and(char::is_whitespace) && after.is_none_or(char::is_whitespace) {
            return Some(format!(
                "{} --no-fail-fast{}",
                &command[..end],
                &command[end..]
            ));
        }
        start = end;
    }
    None
}

/// `command` with `--no-fail-fast` after its `test` or `nextest run` word, or `None` when
/// it is no plain Cargo test command, already has the flag, has a `--` argument, or names
/// one test target and at most one package. A stop at the first failed target hides
/// nothing then.
pub fn no_fail_fast(command: &str) -> Option<String> {
    if crate::nextest::is_nextest_run(command) {
        let words = command::words(command);
        if words.iter().any(|word| word == "--no-fail-fast") {
            return None;
        }
        return insert_no_fail_fast(command);
    }
    let words = command::words(command);
    let at = words.iter().position(|word| word == "test")?;
    if !command::is_cargo_command(command)
        || words[at..]
            .iter()
            .any(|word| word == "--no-fail-fast" || word == "--")
        || selection(command).is_some_and(|(packages, targets)| packages <= 1 && targets == 1)
    {
        return None;
    }
    insert_no_fail_fast(command)
}

/// `command` with `--no-fail-fast` after its `test` or `nextest run` word when it is a
/// whole-suite Cargo test command with `--workspace` or without a package selection, or
/// `None` when it is not, already has the flag, or names a package. The first run of
/// `build` then completes its report without a second full run (contract §6, "`build`: a
/// failed test command").
pub fn upfront_no_fail_fast(command: &str) -> Option<String> {
    if crate::nextest::is_nextest_run(command) {
        let words = command::words(command);
        if words.iter().any(|word| word == "--no-fail-fast") {
            return None;
        }
        let at = words.iter().position(|word| word == "nextest")? + 2;
        let args = &words[at..];
        let before_separator: Vec<&String> = args.iter().take_while(|word| *word != "--").collect();
        let workspace = before_separator
            .iter()
            .any(|word| matches!(word.as_str(), "--workspace" | "--all"));
        let package = before_separator.iter().any(|word| {
            matches!(word.as_str(), "-p" | "--package")
                || word.starts_with("--package=")
                || (word.starts_with("-p") && word.len() > 2)
        });
        if !workspace && package {
            return None;
        }
        return insert_no_fail_fast(command);
    }
    if !command::is_cargo_command(command) {
        return None;
    }
    let words = command::words(command);
    let at = words.iter().position(|word| word == "test")?;
    let args = &words[at + 1..];
    if args.iter().any(|word| word == "--no-fail-fast") {
        return None;
    }
    let before_separator: Vec<&String> = args.iter().take_while(|word| *word != "--").collect();
    let workspace = before_separator
        .iter()
        .any(|word| matches!(word.as_str(), "--workspace" | "--all"));
    let package = before_separator.iter().any(|word| {
        matches!(word.as_str(), "-p" | "--package")
            || word.starts_with("--package=")
            || (word.starts_with("-p") && word.len() > 2)
    });
    if !workspace && package {
        return None;
    }
    insert_no_fail_fast(command)
}

/// The `--no-fail-fast` command that completes the report of the fail-fast `command` that
/// failed with `output`, or `None` when the first run is no fail-fast report or the command
/// cannot get the flag.
fn completion_command(command: &str, output: &str) -> Option<String> {
    if crate::nextest::is_nextest_run(command) {
        let first = test_targets::cargo_failed_tests(command, output)?;
        if !first.fail_fast {
            return None;
        }
        return no_fail_fast(command);
    }
    let first = test_targets::cargo_failed_tests(command, output)
        .or_else(|| test_targets::cargo_identified_failed_tests(command, output))?;
    if !first.fail_fast || !test_targets::identified_output_agrees(output, &first) {
        return None;
    }
    no_fail_fast(command)
}

/// The complete report of a fail-fast `command` that failed with `output`: ADLC runs
/// `command` with `--no-fail-fast` on the tree. It returns that command, its exit code, its
/// output and its failed tests, which must hold each failed test of the first run. `None`
/// when the first run is no fail-fast report, or the second run gives no complete report.
fn complete_run(
    ctx: &Ctx,
    step: &str,
    id: &str,
    command: &str,
    output: &str,
) -> Option<(String, i32, String, Vec<BaseFailedTest>)> {
    let nextest = crate::nextest::is_nextest_run(command);
    let first = if nextest {
        test_targets::cargo_failed_tests(command, output)?
    } else {
        test_targets::cargo_failed_tests(command, output)
            .or_else(|| test_targets::cargo_identified_failed_tests(command, output))?
    };
    if !first.fail_fast || (!nextest && !test_targets::identified_output_agrees(output, &first)) {
        return None;
    }
    let full = no_fail_fast(command)?;
    let limits = crate::steps::limits(ctx, step, &format!("{id}-complete")).ok()?;
    let ran = command::run_test(ctx.top, &full, &limits).ok()?;
    let exit = complete(&ran)?;
    let full_output = limits
        .log
        .as_ref()
        .and_then(|log| command::read_regular(log).ok())
        .filter(|bytes| bytes.len() < command::LOG_BYTES)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())?;
    let tests = report(&full, &full_output, &roots(ctx.top))?;
    first
        .tests
        .iter()
        .all(|test| {
            tests
                .iter()
                .any(|found| found.target == test.target && found.name == test.name)
        })
        .then_some((full, exit, full_output, tests))
}

/// Whether ADLC holds the whole output of a run that failed with an exit code.
fn complete(ran: &Ran) -> Option<i32> {
    match ran.exit {
        Exit::Code(code) if code != 0 && !ran.late_output && ran.stderr.is_some() => Some(code),
        _ => None,
    }
}

/// The failure text that the record keeps: the output without passing test lines, cut to
/// the record's limit.
fn kept_log(output: &str) -> String {
    let trimmed =
        test_targets::without_passing_tests(output, adlc_evidence::BASE_FAILURES_LOG_BYTES);
    adlc_evidence::base_failures_log(&trimmed.text)
}

/// The shared decision of the run-base failure rule for a failed test command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    /// Every failed test fails the same way on the run base.
    SameOnBase,
    /// Every failed test is a known base failure that the base passed or failed with other
    /// lines in this check.
    KnownOnBase,
    /// The usual failure path: the change can cause the failure or the base gives no proof.
    Refuse,
}

impl Rule {
    /// Whether the check goes on past this failure.
    pub(crate) fn continues(self) -> bool {
        !matches!(self, Self::Refuse)
    }
}

/// The shared decision for a check whose failed test commands were sorted. `verified` holds
/// each command's decision. `known_seen` is whether any command used a known base failure.
pub(crate) fn decide(decisions: &[Rule], known_seen: bool) -> Rule {
    if !decisions.is_empty() && decisions.iter().all(|rule| *rule == Rule::SameOnBase) {
        Rule::SameOnBase
    } else if !decisions.is_empty()
        && known_seen
        && decisions
            .iter()
            .all(|rule| matches!(rule, Rule::SameOnBase | Rule::KnownOnBase))
    {
        Rule::KnownOnBase
    } else {
        Rule::Refuse
    }
}

/// The result of verifying one failed test command on the run base.
pub(crate) struct VerifyOutcome {
    /// Whether the failure is verified completely.
    pub(crate) verified: bool,
    /// Whether every failed test is a known base failure that the base passed or failed
    /// with other lines in this check.
    pub(crate) seen_on_base: bool,
    /// A sentence for the refusal when ADLC skipped evidence, such as the completion run.
    pub(crate) note: Option<String>,
}

impl VerifyOutcome {
    /// The shared rule's decision for this failed test command.
    pub(crate) fn rule(&self) -> Rule {
        if self.verified {
            Rule::SameOnBase
        } else if self.seen_on_base {
            Rule::KnownOnBase
        } else {
            Rule::Refuse
        }
    }
}

/// A duration in seconds for a refusal.
fn seconds(duration: Duration) -> String {
    format!("{:.1}", duration.as_secs_f64())
}

fn test_passed(output: &str, name: &str) -> bool {
    output.lines().any(|line| {
        let line = line.trim();
        line.starts_with(&format!("test {name}")) && line.ends_with("... ok")
    })
}

fn test_passed_in(command: &str, output: &str, test: &test_targets::FailedTest) -> bool {
    if crate::nextest::is_nextest_run(command) {
        crate::nextest::test_passed(output, test)
    } else {
        test_passed(output, &test.name)
    }
}

fn passed_outcomes(
    tests: &[BaseFailedTest],
) -> BTreeMap<(String, String), (bool, Vec<String>, i32)> {
    tests
        .iter()
        .map(|test| {
            (
                (test.target.clone(), test.name.clone()),
                (true, Vec::new(), 0),
            )
        })
        .collect()
}

fn head_lines_for(
    ctx: &Ctx,
    command: &str,
    output: &str,
    found: &test_targets::FailedTests,
    test: &test_targets::FailedTest,
) -> Option<Vec<String>> {
    let _ = found;
    let blocks = failure_blocks(command, output)?;
    let block = blocks.get(&(test.target.clone(), test.name.clone()))?;
    let lines = crate::static_base::failure_lines(&block.join("\n"), &roots(ctx.top));
    (!lines.is_empty()).then_some(lines)
}

fn build_known_command(
    ctx: &Ctx,
    command: &str,
    exit: i32,
    output: &str,
    tests: &[BaseFailedTest],
    outcomes: &BTreeMap<(String, String), (bool, Vec<String>, i32)>,
) -> Option<KnownBaseFailureCommand> {
    let mut failures = Vec::new();
    for test in tests {
        if !plain_field(&test.name) || test.lines.is_empty() {
            return None;
        }
        let source = known_failure(ctx.run_dir, &test.target, &test.name)?;
        let (passed, base_lines, base_exit) = outcomes
            .get(&(test.target.clone(), test.name.clone()))
            .cloned()
            .unwrap_or((false, Vec::new(), 1));
        let base_run = if passed {
            "passed"
        } else if base_lines == test.lines && !base_lines.is_empty() {
            "same-lines"
        } else {
            "other-lines"
        };
        failures.push(KnownBaseFailure {
            target: test.target.clone(),
            name: test.name.clone(),
            lines: test.lines.clone(),
            source_step: source.step,
            source_log: source.log,
            source_lines: source.lines,
            base_run: base_run.into(),
            base_exit: if passed { 0 } else { base_exit },
        });
    }
    failures.sort_by(|a, b| (&a.target, &a.name).cmp(&(&b.target, &b.name)));
    Some(KnownBaseFailureCommand {
        command: command.to_owned(),
        exit,
        log: kept_log(output),
        failures,
    })
}

fn known_enabled(ctx: &Ctx) -> bool {
    !matches!(
        crate::config::test_on_failure(ctx.top, crate::config::At::Run(ctx.run_dir)),
        Ok(crate::config::OnFailureSetting::Ask)
    )
}

/// The export of the run base, with the resolved base commit and its Git tree. `None` when
/// the base or HEAD cannot be read or the export fails.
pub(crate) fn base_export(ctx: &Ctx) -> Option<(BaseExport, String, String)> {
    let base = changes::base(ctx.run_dir).ok()?;
    let base = base_proof::resolve_commit(ctx.top, &base).ok()?;
    let head = base_proof::resolve_commit(ctx.top, "HEAD").ok()?;
    let base_tree = adlc_evidence::subject(ctx.top, &base, None).ok()?.git_tree;
    let tree = BaseExport::new(ctx.top, &base, &head, &[]).ok()?;
    Some((tree, base, base_tree))
}

/// The export of the run base, made at the first verification, and the base commit and tree.
pub(crate) struct Verifier {
    export: Option<Option<(BaseExport, String, String)>>,
    verified: Vec<BaseFailureCommand>,
    known: Vec<KnownBaseFailureCommand>,
    seen_on_base: usize,
    pending_known: Option<KnownBaseFailureCommand>,
    records: Vec<VerdictRecord>,
}

impl Verifier {
    pub(crate) fn new() -> Self {
        Self {
            export: None,
            verified: Vec::new(),
            known: Vec::new(),
            seen_on_base: 0,
            pending_known: None,
            records: Vec::new(),
        }
    }

    /// Whether the failed test command `command`, whose complete output is `output`, failed
    /// only in tests that fail the same way on the run base. Each failed test must be
    /// `outside` the run's own tests. A verified command is kept for the record. Its base
    /// run's log is `output/<step>/<id>-base.log`, and the narrow base run of a command with
    /// no complete report logs to `output/<step>/<id>-base-narrow.log`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn verify(
        &mut self,
        ctx: &Ctx,
        step: &str,
        id: &str,
        command: &str,
        ran: &Ran,
        output: Option<&str>,
        outside: &dyn Fn(&BaseFailedTest) -> bool,
    ) -> VerifyOutcome {
        self.pending_known = None;
        let (found, verdict, tests, note) =
            self.check(ctx, step, id, command, ran, output, outside);
        self.records.push(VerdictRecord {
            command: command.to_owned(),
            verdict: verdict.clone(),
            tests: tests.clone(),
        });
        let verified = found.is_some()
            && matches!(verdict, BaseVerdict::SameComplete | BaseVerdict::SameNarrow);
        if let Some(found) = found {
            self.verified.push(found);
        }
        let seen_on_base = verdict == BaseVerdict::SeenOnBase;
        if (verified || seen_on_base)
            && let Some(known) = self.pending_known.take()
        {
            self.known.push(known);
        }
        if seen_on_base {
            self.seen_on_base += 1;
        }
        VerifyOutcome {
            verified,
            seen_on_base,
            note,
        }
    }

    /// Verify the failed tests of a rerun on an unchanged tree. `command` is the command
    /// whose failure the run records, `rerun_command` is the command that reran only its
    /// failed tests, and `output` is the rerun output. It runs only the failed tests on the
    /// exact run base and records the verdict for `command` (contract §6, "the named failed
    /// tests first on a retry").
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn verify_narrow_repeat(
        &mut self,
        ctx: &Ctx,
        step: &str,
        id: &str,
        command: &str,
        rerun_command: &str,
        ran: &Ran,
        output: &str,
        outside: &dyn Fn(&BaseFailedTest) -> bool,
    ) -> VerifyOutcome {
        self.pending_known = None;
        let (found, verdict, tests) = match complete(ran) {
            None => (
                None,
                BaseVerdict::NoVerdict("the rerun did not give a complete output".into()),
                Vec::new(),
            ),
            Some(exit) => {
                match test_targets::cargo_identified_failed_tests(rerun_command, output) {
                    None => (
                        None,
                        BaseVerdict::NoVerdict(
                            "ADLC could not name the failed tests of the rerun".into(),
                        ),
                        Vec::new(),
                    ),
                    Some(found) => {
                        let (record, verdict, names) = self
                            .narrow_found(ctx, step, id, command, exit, output, &found, outside);
                        (record, verdict, names)
                    }
                }
            }
        };
        self.records.push(VerdictRecord {
            command: command.to_owned(),
            verdict: verdict.clone(),
            tests,
        });
        let verified = found.is_some()
            && matches!(verdict, BaseVerdict::SameComplete | BaseVerdict::SameNarrow);
        if let Some(found) = found {
            self.verified.push(found);
        }
        let seen_on_base = verdict == BaseVerdict::SeenOnBase;
        if (verified || seen_on_base)
            && let Some(known) = self.pending_known.take()
        {
            self.known.push(known);
        }
        if seen_on_base {
            self.seen_on_base += 1;
        }
        VerifyOutcome {
            verified,
            seen_on_base,
            note: None,
        }
    }

    /// Records that a failed command could not be verified, so the aggregate verdict does
    /// not claim a result that another failed command contradicts.
    pub(crate) fn record_no_verdict(&mut self, command: &str, reason: &str) {
        self.records.push(VerdictRecord {
            command: command.to_owned(),
            verdict: BaseVerdict::NoVerdict(reason.to_owned()),
            tests: Vec::new(),
        });
    }

    /// The verdict of the last failed check's commands.
    pub(crate) fn verdict(&self) -> BaseVerdict {
        if self
            .records
            .iter()
            .any(|record| record.verdict == BaseVerdict::PassesOnBase)
        {
            return BaseVerdict::PassesOnBase;
        }
        if !self.records.is_empty()
            && self
                .records
                .iter()
                .all(|record| record.verdict == BaseVerdict::SameComplete)
        {
            return BaseVerdict::SameComplete;
        }
        if !self.records.is_empty()
            && self.records.iter().all(|record| {
                matches!(
                    record.verdict,
                    BaseVerdict::SameComplete | BaseVerdict::SameNarrow
                )
            })
        {
            return BaseVerdict::SameNarrow;
        }
        if self.seen_on_base > 0
            && self.records.iter().all(|record| {
                matches!(
                    record.verdict,
                    BaseVerdict::SameComplete | BaseVerdict::SameNarrow | BaseVerdict::SeenOnBase
                )
            })
        {
            return BaseVerdict::SeenOnBase;
        }
        if let Some(record) = self
            .records
            .iter()
            .find(|record| record.verdict == BaseVerdict::Differs)
        {
            let _ = record;
            return BaseVerdict::Differs;
        }
        self.records.first().map_or_else(
            || BaseVerdict::NoVerdict("no failed build check was recorded".into()),
            |r| r.verdict.clone(),
        )
    }

    pub(crate) fn records(&self) -> &[VerdictRecord] {
        &self.records
    }

    fn base_export(&mut self, ctx: &Ctx) -> Option<&(BaseExport, String, String)> {
        self.export.get_or_insert_with(|| base_export(ctx)).as_ref()
    }

    #[allow(clippy::too_many_arguments)]
    fn check(
        &mut self,
        ctx: &Ctx,
        step: &str,
        id: &str,
        command: &str,
        ran: &Ran,
        output: Option<&str>,
        outside: &dyn Fn(&BaseFailedTest) -> bool,
    ) -> (
        Option<BaseFailureCommand>,
        BaseVerdict,
        Vec<String>,
        Option<String>,
    ) {
        let Some(exit) = complete(ran) else {
            return (
                None,
                BaseVerdict::NoVerdict("the command did not give a complete output".into()),
                Vec::new(),
                None,
            );
        };
        let Some(output) = output else {
            return (
                None,
                BaseVerdict::NoVerdict("the output of the command was cut".into()),
                Vec::new(),
                None,
            );
        };
        if let Some(tests) = report(command, output, &roots(ctx.top)) {
            let (found, verdict, names) =
                self.complete_on_base(ctx, step, id, command, output, exit, tests, outside);
            return (found, verdict, names, None);
        }
        // Cheapest evidence first: run only the failed tests on the run base.
        let (found, verdict, names) = self.narrow(ctx, step, id, command, exit, output, outside);
        if verdict != BaseVerdict::SameNarrow {
            return (found, verdict, names, None);
        }
        let Some(full) = completion_command(command, output) else {
            return (found, verdict, names, None);
        };
        let remaining = ctx
            .deadline
            .saturating_duration_since(adlc_base::clock::now());
        if let Some((ms, _)) = crate::command::running::earlier(ctx.run_dir, &full) {
            let expected = Duration::from_millis(ms);
            if expected > remaining {
                let note = format!(
                    "ADLC skipped the `--no-fail-fast` completion run `{full}`: its last run took {} s, and only {} s of the step budget was left.",
                    seconds(expected),
                    seconds(remaining)
                );
                return (found, verdict, names, Some(note));
            }
        }
        let Some((full, exit, full_output, tests)) = complete_run(ctx, step, id, command, output)
        else {
            return (found, verdict, names, None);
        };
        let (found, verdict, names) =
            self.complete_on_base(ctx, step, id, &full, &full_output, exit, tests, outside);
        (found, verdict, names, None)
    }

    /// The verdict for a complete report of `command` on the checked tree: run only the
    /// named failed tests on the run base, and keep the verdict names and rules.
    #[allow(clippy::too_many_arguments)]
    fn complete_on_base(
        &mut self,
        ctx: &Ctx,
        step: &str,
        id: &str,
        command: &str,
        output: &str,
        exit: i32,
        tests: Vec<BaseFailedTest>,
        outside: &dyn Fn(&BaseFailedTest) -> bool,
    ) -> (Option<BaseFailureCommand>, BaseVerdict, Vec<String>) {
        let names: Vec<String> = tests.iter().map(|test| test.name.clone()).collect();
        if !tests.iter().all(outside) {
            return (None, BaseVerdict::Differs, names);
        }
        let Some(base) = self.base_export(ctx) else {
            return (
                None,
                BaseVerdict::NoVerdict("ADLC could not export the run base".into()),
                names,
            );
        };
        let (tree, _, _) = base;
        let Ok(limits) = crate::steps::limits(ctx, step, &format!("{id}-base")) else {
            return (
                None,
                BaseVerdict::NoVerdict("no step budget was left for the base run".into()),
                names,
            );
        };
        let base_command = if command::is_cargo_command(command) {
            let Some(found) = test_targets::cargo_failed_tests(command, output)
                .or_else(|| test_targets::cargo_identified_failed_tests(command, output))
            else {
                return (
                    None,
                    BaseVerdict::NoVerdict("ADLC could not name the failed tests".into()),
                    names,
                );
            };
            let Some(rerun) = test_targets::failed_tests_rerun(command, &found.tests) else {
                return (
                    None,
                    BaseVerdict::NoVerdict(
                        "ADLC could not build a command for only the failed tests".into(),
                    ),
                    names,
                );
            };
            rerun
        } else {
            command.to_owned()
        };
        let Ok((base_ran, _)) = base_proof::run_in_export(tree, &base_command, &limits, &[]) else {
            return (
                None,
                BaseVerdict::NoVerdict("the base run could not start".into()),
                names,
            );
        };
        let Some(base_output) = limits
            .log
            .as_ref()
            .and_then(|log| command::read_regular(log).ok())
            .filter(|bytes| bytes.len() < command::LOG_BYTES)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        else {
            return (
                None,
                BaseVerdict::NoVerdict("the base output was cut".into()),
                names,
            );
        };
        let base_log = format!("output/{step}/{id}-base.log");
        if base_ran.passed() {
            let all_passed = test_targets::cargo_failed_tests(&base_command, &base_output)
                .is_none()
                && tests.iter().all(|test| {
                    test_passed_in(
                        &base_command,
                        &base_output,
                        &test_targets::FailedTest {
                            target: test.target.clone(),
                            name: test.name.clone(),
                        },
                    )
                });
            if all_passed {
                if known_enabled(ctx)
                    && let Some(known) = build_known_command(
                        ctx,
                        command,
                        exit,
                        output,
                        &tests,
                        &passed_outcomes(&tests),
                    )
                {
                    self.pending_known = Some(known);
                    return (None, BaseVerdict::SeenOnBase, names);
                }
                return (None, BaseVerdict::PassesOnBase, names);
            }
            return (
                None,
                BaseVerdict::NoVerdict(
                    "the base output did not show that each test ran and passed".into(),
                ),
                names,
            );
        }
        let Some(base_exit) = complete(&base_ran) else {
            return (
                None,
                BaseVerdict::NoVerdict("the base run gave no complete output".into()),
                names,
            );
        };
        let Some(on_base) = report(&base_command, &base_output, &roots(&tree.path())) else {
            return (
                None,
                BaseVerdict::NoVerdict("the base output was not a complete report".into()),
                names,
            );
        };
        let _ = record_known(ctx.run_dir, step, &base_log, &on_base);
        let mut outcomes: BTreeMap<(String, String), (bool, Vec<String>, i32)> = BTreeMap::new();
        for test in &tests {
            let key = (test.target.clone(), test.name.clone());
            if let Some(base_test) = on_base
                .iter()
                .find(|base_test| base_test.target == test.target && base_test.name == test.name)
            {
                outcomes.insert(key, (false, base_test.lines.clone(), base_exit));
            } else if test_passed_in(
                &base_command,
                &base_output,
                &test_targets::FailedTest {
                    target: test.target.clone(),
                    name: test.name.clone(),
                },
            ) {
                outcomes.insert(key, (true, Vec::new(), 0));
            } else {
                outcomes.insert(key, (false, Vec::new(), base_exit));
            }
        }
        if tests.iter().all(|test| on_base.contains(test)) {
            let record = BaseFailureCommand {
                command: command.to_owned(),
                exit,
                base_exit,
                tests: tests.clone(),
                log: kept_log(output),
                base_log: kept_log(&base_output),
            };
            if let Some(known) = build_known_command(ctx, command, exit, output, &tests, &outcomes)
            {
                self.pending_known = Some(known);
            }
            return (Some(record), BaseVerdict::SameComplete, names);
        }
        if known_enabled(ctx)
            && let Some(known) = build_known_command(ctx, command, exit, output, &tests, &outcomes)
        {
            self.pending_known = Some(known);
            return (None, BaseVerdict::SeenOnBase, names);
        }
        (None, BaseVerdict::Differs, names)
    }

    #[allow(clippy::too_many_arguments)]
    fn narrow(
        &mut self,
        ctx: &Ctx,
        step: &str,
        id: &str,
        command: &str,
        exit: i32,
        output: &str,
        outside: &dyn Fn(&BaseFailedTest) -> bool,
    ) -> (Option<BaseFailureCommand>, BaseVerdict, Vec<String>) {
        if !command::is_cargo_command(command) {
            return (
                None,
                BaseVerdict::NoVerdict(
                    "the command is not a Cargo command, so ADLC cannot run the failed tests alone"
                        .into(),
                ),
                Vec::new(),
            );
        }
        let Some(found) = test_targets::cargo_failed_tests(command, output)
            .or_else(|| test_targets::cargo_identified_failed_tests(command, output))
        else {
            return (
                None,
                BaseVerdict::NoVerdict("ADLC could not name the failed tests".into()),
                Vec::new(),
            );
        };
        self.narrow_found(ctx, step, id, command, exit, output, &found, outside)
    }

    #[allow(clippy::too_many_arguments)]
    fn narrow_found(
        &mut self,
        ctx: &Ctx,
        step: &str,
        id: &str,
        command: &str,
        exit: i32,
        output: &str,
        found: &test_targets::FailedTests,
        outside: &dyn Fn(&BaseFailedTest) -> bool,
    ) -> (Option<BaseFailureCommand>, BaseVerdict, Vec<String>) {
        let names: Vec<String> = found.tests.iter().map(|test| test.name.clone()).collect();
        if found.tests.is_empty() {
            return (
                None,
                BaseVerdict::NoVerdict("ADLC named no failed test".into()),
                names,
            );
        }
        if !found.tests.iter().all(|test| {
            outside(&BaseFailedTest {
                target: test.target.clone(),
                name: test.name.clone(),
                lines: Vec::new(),
            })
        }) {
            return (None, BaseVerdict::Differs, names);
        }
        let Some(base) = self.base_export(ctx) else {
            return (
                None,
                BaseVerdict::NoVerdict("ADLC could not export the run base".into()),
                names,
            );
        };
        let (tree, _, _) = base;
        let limits = match crate::steps::limits(ctx, step, &format!("{id}-base-narrow")) {
            Ok(limits) => limits,
            Err(error) => {
                return (
                    None,
                    BaseVerdict::NoVerdict(format!(
                        "no step budget was left for the narrow base run: {}",
                        error.message
                    )),
                    names,
                );
            }
        };
        let Some(narrow_command) = test_targets::failed_tests_rerun(command, &found.tests) else {
            return (
                None,
                BaseVerdict::NoVerdict(
                    "ADLC could not build a command for only the failed tests".into(),
                ),
                names,
            );
        };
        let Ok((base_ran, _)) = base_proof::run_in_export(tree, &narrow_command, &limits, &[])
        else {
            return (
                None,
                BaseVerdict::NoVerdict("the narrow base run could not start".into()),
                names,
            );
        };
        if matches!(base_ran.exit, Exit::TimedOut) {
            return (
                None,
                BaseVerdict::NoVerdict("the narrow base run stopped at its time limit".into()),
                names,
            );
        }
        let Some(base_output) = limits
            .log
            .as_ref()
            .and_then(|log| command::read_regular(log).ok())
            .filter(|bytes| bytes.len() < command::LOG_BYTES)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        else {
            return (
                None,
                BaseVerdict::NoVerdict("the narrow base output was cut".into()),
                names,
            );
        };
        let base_log = format!("output/{step}/{id}-base-narrow.log");
        if base_ran.passed() {
            let all_passed = (found.fail_fast
                || test_targets::cargo_failed_tests(&narrow_command, &base_output).is_none())
                && found
                    .tests
                    .iter()
                    .all(|test| test_passed_in(&narrow_command, &base_output, test));
            if all_passed {
                let head_tests: Vec<BaseFailedTest> = found
                    .tests
                    .iter()
                    .map(|test| BaseFailedTest {
                        target: test.target.clone(),
                        name: test.name.clone(),
                        lines: head_lines_for(ctx, command, output, found, test)
                            .unwrap_or_default(),
                    })
                    .collect();
                if known_enabled(ctx)
                    && head_tests.iter().all(|test| !test.lines.is_empty())
                    && let Some(known) = build_known_command(
                        ctx,
                        command,
                        exit,
                        output,
                        &head_tests,
                        &passed_outcomes(&head_tests),
                    )
                {
                    self.pending_known = Some(known);
                    return (None, BaseVerdict::SeenOnBase, names);
                }
                return (None, BaseVerdict::PassesOnBase, names);
            }
            return (
                None,
                BaseVerdict::NoVerdict(
                    "the narrow base output did not show that each test ran and passed".into(),
                ),
                names,
            );
        }
        let Some(base_exit) = complete(&base_ran) else {
            return (
                None,
                BaseVerdict::NoVerdict("the narrow base run gave no complete output".into()),
                names,
            );
        };
        // Each named test must have run and failed on the base, by name and target, and the
        // whole output must agree with that selection.
        let Some(base_found) =
            test_targets::cargo_identified_failed_tests(&narrow_command, &base_output)
        else {
            return (
                None,
                BaseVerdict::NoVerdict(
                    "the narrow base output did not name each failed test by target".into(),
                ),
                names,
            );
        };
        let base_roots = roots(&tree.path());
        let base_blocks = failure_blocks(&narrow_command, &base_output);
        let mut base_tests = Vec::new();
        for test in &base_found.tests {
            let lines = base_blocks
                .as_ref()
                .and_then(|blocks| blocks.get(&(test.target.clone(), test.name.clone())))
                .map(|block| crate::static_base::failure_lines(&block.join("\n"), &base_roots))
                .unwrap_or_default();
            base_tests.push(BaseFailedTest {
                target: test.target.clone(),
                name: test.name.clone(),
                lines,
            });
        }
        let _ = record_known(ctx.run_dir, step, &base_log, &base_tests);
        if found.tests.len() != base_found.tests.len()
            || !found
                .tests
                .iter()
                .all(|test| base_found.tests.contains(test))
        {
            return (
                None,
                BaseVerdict::NoVerdict(
                    "the narrow base output did not name each failed test".into(),
                ),
                names,
            );
        }
        let head_roots = roots(ctx.top);
        let head_blocks = failure_blocks(command, output);
        let mut tests = Vec::new();
        let mut outcomes: BTreeMap<(String, String), (bool, Vec<String>, i32)> = BTreeMap::new();
        let mut same = true;
        for test in &found.tests {
            let key = (test.target.clone(), test.name.clone());
            let head_lines = head_blocks
                .as_ref()
                .and_then(|blocks| blocks.get(&key))
                .map(|block| crate::static_base::failure_lines(&block.join("\n"), &head_roots))
                .unwrap_or_default();
            let base_lines = base_tests
                .iter()
                .find(|base| base.target == test.target && base.name == test.name)
                .map(|base| base.lines.clone())
                .unwrap_or_default();
            let lines_equal = !head_lines.is_empty() && head_lines == base_lines;
            if !lines_equal {
                same = false;
            }
            outcomes.insert(key, (false, base_lines, base_exit));
            if !head_lines.is_empty() {
                tests.push(BaseFailedTest {
                    target: test.target.clone(),
                    name: test.name.clone(),
                    lines: head_lines,
                });
            }
        }
        tests.sort();
        if same
            && tests
                .windows(2)
                .all(|pair| (&pair[0].target, &pair[0].name) != (&pair[1].target, &pair[1].name))
        {
            if let Some(known) = build_known_command(ctx, command, exit, output, &tests, &outcomes)
            {
                self.pending_known = Some(known);
            }
            let record = BaseFailureCommand {
                command: command.to_owned(),
                exit,
                base_exit,
                tests,
                log: kept_log(output),
                base_log: kept_log(&base_output),
            };
            return (Some(record), BaseVerdict::SameNarrow, names);
        }
        if tests.len() == found.tests.len()
            && !tests.is_empty()
            && known_enabled(ctx)
            && let Some(known) = build_known_command(ctx, command, exit, output, &tests, &outcomes)
        {
            self.pending_known = Some(known);
            return (None, BaseVerdict::SeenOnBase, names);
        }
        if tests.len() != found.tests.len() {
            return (
                None,
                BaseVerdict::NoVerdict(
                    "the narrow base output did not name each failed test".into(),
                ),
                names,
            );
        }
        if same {
            return (
                None,
                BaseVerdict::NoVerdict("a failed test gave no failure line on the run base".into()),
                names,
            );
        }
        (None, BaseVerdict::Differs, names)
    }

    /// Whether any failed command was a known base failure that the base did not fail the
    /// same way in this check.
    pub(crate) fn has_known(&self) -> bool {
        self.seen_on_base > 0
    }

    /// Save the record of a check at `step` whose failures are known base failures.
    pub(crate) fn save_known(self, ctx: &Ctx, step: &str) -> Result<(), PackError> {
        let Some(Some((_, base, base_tree))) = self.export else {
            return Err(error("ADLC has no export of the run base."));
        };
        let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
            .map_err(|e| PackError::new(e.message, e.next))?
            .git_tree;
        save_known(
            ctx.run_dir,
            &KnownBaseFailures {
                schema: adlc_evidence::KNOWN_BASE_FAILURES_SCHEMA.into(),
                step: step.into(),
                tree,
                base,
                base_tree,
                commands: self.known,
            },
        )
    }

    /// The commands that ADLC verified, in run order.
    pub(crate) fn verified(&self) -> usize {
        self.verified.len()
    }

    /// Save the record of a check at `step` whose failed commands ADLC all verified.
    pub(crate) fn save(self, ctx: &Ctx, step: &str) -> Result<(), PackError> {
        let Some(Some((_, base, base_tree))) = self.export else {
            return Err(error("ADLC has no export of the run base."));
        };
        let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
            .map_err(|e| PackError::new(e.message, e.next))?
            .git_tree;
        save(
            ctx.run_dir,
            &BaseFailures {
                schema: adlc_evidence::BASE_FAILURES_SCHEMA.into(),
                step: step.into(),
                tree,
                base,
                base_tree,
                commands: self.verified,
            },
        )
    }
}

/// Remove the old base verdict, or do nothing when there is none.
pub fn clear_verdict(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(VERDICT_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove {VERDICT_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

/// Write the base verdict of a failed `build` check at `tree`.
pub fn save_verdict(
    run_dir: &Path,
    tree: &str,
    records: &[VerdictRecord],
    verdict: &BaseVerdict,
) -> Result<(), PackError> {
    let value = serde_json::json!({
        "schema": VERDICT_SCHEMA,
        "tree": tree,
        "command": records.first().map(|record| record.command.clone()),
        "verdict": verdict.as_str(),
        "reason": verdict.reason(),
        "tests": records.iter().flat_map(|record| record.tests.iter().cloned()).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>(),
        "commands": records.iter().map(VerdictRecord::to_json).collect::<Vec<_>>(),
    });
    let bytes = serde_json::to_vec(&value).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(&run_dir.join(VERDICT_FILE), &bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write {VERDICT_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The base verdict saved for `tree`, or `None` when there is no valid verdict for it.
pub fn verdict_at(run_dir: &Path, tree: &str) -> Option<(String, Option<String>)> {
    let bytes = std::fs::read(run_dir.join(VERDICT_FILE)).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    (value["schema"] == VERDICT_SCHEMA && value["tree"] == tree).then(|| {
        (
            value["verdict"].as_str().unwrap_or("no-verdict").to_owned(),
            value["reason"].as_str().map(str::to_owned),
        )
    })
}

fn error(message: impl Into<String>) -> PackError {
    PackError::new(message, "Call done to run the checks again.")
}

/// Remove the known-base-failure statement record of an earlier check.
pub fn clear_known_statement(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(KNOWN_STATEMENT_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove {KNOWN_STATEMENT_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

/// Remove the record, so a later check never reads an earlier one.
pub fn clear(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove {FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

fn save(run_dir: &Path, record: &BaseFailures) -> Result<(), PackError> {
    if let Some(problem) = record.shape_problem() {
        return Err(error(format!(
            "The base failure record is not valid: {problem}."
        )));
    }
    let bytes = serde_json::to_vec(record).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(&run_dir.join(FILE), &bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write {FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

fn save_known(run_dir: &Path, record: &KnownBaseFailures) -> Result<(), PackError> {
    if let Some(problem) = record.shape_problem() {
        return Err(error(format!(
            "The known base failure record is not valid: {problem}."
        )));
    }
    let bytes = serde_json::to_vec(record).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(&run_dir.join(KNOWN_STATEMENT_FILE), &bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write {KNOWN_STATEMENT_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The known-base-failure record of the check at `step` on `tree`, for its statement.
pub fn known_statement_record(run_dir: &Path, step: &str, tree: &str) -> Option<KnownBaseFailures> {
    let bytes = std::fs::read(run_dir.join(KNOWN_STATEMENT_FILE)).ok()?;
    let record: KnownBaseFailures = serde_json::from_slice(&bytes).ok()?;
    (record.shape_problem().is_none() && record.step == step && record.tree == tree)
        .then_some(record)
}

/// The record of the check at `step` on `tree`, for its statement, or `None` when the last
/// check saved none for them.
pub fn statement_record(run_dir: &Path, step: &str, tree: &str) -> Option<BaseFailures> {
    let bytes = std::fs::read(run_dir.join(FILE)).ok()?;
    let record: BaseFailures = serde_json::from_slice(&bytes).ok()?;
    (record.shape_problem().is_none() && record.step == step && record.tree == tree)
        .then_some(record)
}

/// The verified base failures of the latest passing `build` or `static-checks` statement
/// after the base boundary, when its evidence matches it.
pub fn latest_base_failures(top: &Path, run: &str) -> Option<BaseFailures> {
    let entries = adlc_evidence::checked_chain(top, run).ok()?;
    let statements: Vec<adlc_evidence::Statement> = entries
        .iter()
        .map(|(_, bytes)| serde_json::from_slice(bytes).ok())
        .collect::<Option<_>>()?;
    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    let statement = statements[start..].iter().rev().find(|statement| {
        matches!(statement.predicate.step.as_str(), "build" | "static-checks")
            && statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == adlc_evidence::BASE_FAILURES_EVIDENCE)
    })?;
    let entry = statement
        .predicate
        .evidence
        .iter()
        .find(|entry| entry.name == adlc_evidence::BASE_FAILURES_EVIDENCE)?;
    let bytes = adlc_evidence::read_evidence(top, run, entry).ok()??;
    let record: BaseFailures = serde_json::from_slice(&bytes).ok()?;
    record.matches_statement(statement).then_some(record)
}

/// The latest passing `build` or `static-checks` statement after the base boundary with a
/// valid known-base-failure record, when its evidence matches it.
pub fn latest_known_base_failures(top: &Path, run: &str) -> Option<KnownBaseFailures> {
    let entries = adlc_evidence::checked_chain(top, run).ok()?;
    let statements: Vec<adlc_evidence::Statement> = entries
        .iter()
        .map(|(_, bytes)| serde_json::from_slice(bytes).ok())
        .collect::<Option<_>>()?;
    let start = adlc_evidence::after_base_move(
        statements
            .iter()
            .map(|statement| statement.predicate.step.as_str()),
    );
    let statement = statements[start..].iter().rev().find(|statement| {
        matches!(statement.predicate.step.as_str(), "build" | "static-checks")
            && statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == adlc_evidence::KNOWN_BASE_FAILURES_EVIDENCE)
    })?;
    let entry = statement
        .predicate
        .evidence
        .iter()
        .find(|entry| entry.name == adlc_evidence::KNOWN_BASE_FAILURES_EVIDENCE)?;
    let bytes = adlc_evidence::read_evidence(top, run, entry).ok()??;
    let record: KnownBaseFailures = serde_json::from_slice(&bytes).ok()?;
    record.matches_statement(statement).then_some(record)
}

/// The record of a mutation baseline that failed only in known base failures of the build
/// or static-checks of the same tree (contract §6, "Mutation: a baseline that fails on the
/// run base").
pub fn mutation_incomplete_known(
    top: &Path,
    run: &str,
    command: &str,
    ran: &Ran,
) -> Option<KnownBaseFailures> {
    let exit = complete(ran)?;
    let known = latest_known_base_failures(top, run)?;
    let tree = adlc_evidence::subject(top, "HEAD", None).ok()?.git_tree;
    if known.tree != tree {
        return None;
    }
    let known_command = known.commands.iter().find(|c| c.command == command)?;
    let tests = report(command, &ran.tail, &roots(top))?;
    let failures: Vec<KnownBaseFailure> = tests
        .iter()
        .map(|test| {
            let source = known_command
                .failures
                .iter()
                .find(|failure| failure.target == test.target && failure.name == test.name)?;
            Some(KnownBaseFailure {
                target: test.target.clone(),
                name: test.name.clone(),
                lines: test.lines.clone(),
                source_step: source.source_step.clone(),
                source_log: source.source_log.clone(),
                source_lines: source.source_lines.clone(),
                base_run: source.base_run.clone(),
                base_exit: source.base_exit,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    if failures.is_empty() {
        return None;
    }
    Some(KnownBaseFailures {
        schema: adlc_evidence::KNOWN_BASE_FAILURES_SCHEMA.into(),
        step: "mutation".into(),
        tree,
        base: known.base,
        base_tree: known.base_tree,
        commands: vec![KnownBaseFailureCommand {
            command: command.to_owned(),
            exit,
            log: kept_log(&ran.tail),
            failures,
        }],
    })
}

/// Save the known-base-failure record of an incomplete mutation.
pub(crate) fn save_known_mutation(
    run_dir: &Path,
    record: &KnownBaseFailures,
) -> Result<(), PackError> {
    save_known(run_dir, record)
}

/// The record of a mutation baseline that failed only in the verified base failures of the
/// build or static-checks of the same tree (contract §6, "Mutation: a baseline that fails on
/// the run base").
///
/// The baseline must be the same command as a verified build command, on the tree of that
/// build, with a complete report whose failed tests and failure lines are each in the build's
/// record. Any doubt gives `None`.
pub fn mutation_incomplete(
    top: &Path,
    run: &str,
    command: &str,
    ran: &Ran,
) -> Option<BaseFailures> {
    let exit = complete(ran)?;
    let build = latest_base_failures(top, run)?;
    let tree = adlc_evidence::subject(top, "HEAD", None).ok()?.git_tree;
    if build.tree != tree {
        return None;
    }
    let verified = build.commands.iter().find(|c| c.command == command)?;
    let tests = report(command, &ran.tail, &roots(top))?;
    tests
        .iter()
        .all(|test| verified.tests.contains(test))
        .then(|| BaseFailures {
            schema: adlc_evidence::BASE_FAILURES_SCHEMA.into(),
            step: "mutation".into(),
            tree,
            base: build.base.clone(),
            base_tree: build.base_tree.clone(),
            commands: vec![BaseFailureCommand {
                command: command.to_owned(),
                exit,
                base_exit: verified.base_exit,
                tests,
                log: kept_log(&ran.tail),
                base_log: verified.base_log.clone(),
            }],
        })
}

/// Save the record of an incomplete mutation.
pub(crate) fn save_mutation(run_dir: &Path, record: &BaseFailures) -> Result<(), PackError> {
    save(run_dir, record)
}

/// Each failed test of a record once, as `` `<name>` in `<target>` ``, in command order.
pub fn all_tests(record: &BaseFailures) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for test in record
        .commands
        .iter()
        .flat_map(|command| command.tests.iter())
    {
        let line = format!("`{}` in `{}`", test.name, test.target);
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines
}

/// The failed tests of a record, as `` `<name>` in `<target>` `` lines, at most `limit`.
pub fn test_lines(record: &BaseFailures, limit: usize) -> Vec<String> {
    let mut lines = all_tests(record);
    let more = lines.len().saturating_sub(limit);
    lines.truncate(limit);
    if more > 0 {
        lines.push(format!("and {more} more"));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A libtest report of one target with the failed tests `failed`, each with `message`.
    fn target(target: &str, failed: &[(&str, &str)]) -> String {
        let mut out = format!("running {} tests\n", failed.len() + 1);
        out.push_str("test passes ... ok\n");
        for (name, _) in failed {
            out.push_str(&format!("test {name} ... FAILED\n"));
        }
        out.push_str("\nfailures:\n\n");
        for (name, message) in failed {
            out.push_str(&format!(
                "---- {name} stdout ----\nthread '{name}' (4242) panicked at tests/it/a.rs:12:5:\n{message}\n\n"
            ));
        }
        out.push_str("\nfailures:\n");
        for (name, _) in failed {
            out.push_str(&format!("    {name}\n"));
        }
        out.push_str(&format!(
            "\ntest result: FAILED. 1 passed; {} failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n\nerror: test failed, to rerun pass `{target}`\n",
            failed.len()
        ));
        out
    }

    #[test]
    fn a_fail_fast_command_gets_no_fail_fast_after_its_test_word() {
        let rows = [
            (
                "cargo test --offline -p a -p b",
                Some("cargo test --no-fail-fast --offline -p a -p b"),
            ),
            ("./cargo test", Some("./cargo test --no-fail-fast")),
            (
                "CARGO_TERM_COLOR=never cargo test -p a",
                Some("CARGO_TERM_COLOR=never cargo test --no-fail-fast -p a"),
            ),
            ("cargo test --no-fail-fast -p a", None),
            ("cargo test -p a -- --exact x", None),
            ("./cargo test --test new", None),
            ("cargo test -p a --test it", None),
            (
                "cargo test -p a --test it --lib",
                Some("cargo test --no-fail-fast -p a --test it --lib"),
            ),
            (
                "cargo test -p a -p b --test it",
                Some("cargo test --no-fail-fast -p a -p b --test it"),
            ),
            (
                "cargo nextest run --offline -p a",
                Some("cargo nextest run --no-fail-fast --offline -p a"),
            ),
            (
                "cargo nextest run --workspace --offline -E 'test(a)'",
                Some("cargo nextest run --no-fail-fast --workspace --offline -E 'test(a)'"),
            ),
            ("cargo nextest run --offline --no-fail-fast", None),
            ("pytest tests", None),
            ("cargo build", None),
        ];
        for (command, expected) in rows {
            assert_eq!(no_fail_fast(command).as_deref(), expected, "{command}");
        }
        let variants = [
            (
                "cargo test --workspace --offline",
                Some("cargo test --no-fail-fast --workspace --offline"),
            ),
            (
                "cargo test --offline",
                Some("cargo test --no-fail-fast --offline"),
            ),
            (
                "cargo nextest run --workspace --offline",
                Some("cargo nextest run --no-fail-fast --workspace --offline"),
            ),
            (
                "cargo nextest run --offline",
                Some("cargo nextest run --no-fail-fast --offline"),
            ),
            ("cargo nextest run --offline -p a", None),
            ("cargo nextest run --workspace --no-fail-fast", None),
            ("cargo test -p a --offline", None),
            ("cargo test --workspace --no-fail-fast", None),
            ("pytest tests", None),
        ];
        for (command, expected) in variants {
            assert_eq!(
                upfront_no_fail_fast(command).as_deref(),
                expected,
                "{command}"
            );
        }
    }

    #[test]
    fn a_report_names_each_failed_test_with_its_failure_lines_or_nothing() {
        let one = target("-p core --test it", &[("lock::free", "boom")]);
        let two = format!(
            "{}{}error: 2 targets failed:\n    `-p core --lib`\n    `-p core --test it`\n",
            target("-p core --lib", &[("tests::x", "lib")]),
            target("-p core --test it", &[("lock::free", "boom")]),
        );
        let no_block = one.replace("---- lock::free stdout ----\n", "");
        let other_list = two.replace("    `-p core --lib`\n", "    `-p core --test other`\n");
        // Regression for #2452: separate stdout and stderr capture streams can deliver all of
        // stdout (including Doc-tests `running 0 tests` after the failure block) before stderr
        // delivers `to rerun pass`, with ANSI color codes from `CARGO_TERM_COLOR=always`.
        let separated_ci = concat!(
            "running 0 tests\n\n",
            "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n",
            "running 1 test\n",
            "test expected ... ok\n\n",
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n",
            "running 1 test\n",
            "test red_on_base ... FAILED\n\n",
            "failures:\n\n",
            "---- red_on_base stdout ----\n\n",
            "thread 'red_on_base' (12345) panicked at tests/red_base.rs:3:5:\n",
            "synthetic failure on the base\n",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n\n",
            "failures:\n",
            "    red_on_base\n\n",
            "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n",
            "running 0 tests\n\n",
            "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n",
            "\x1b[1m\x1b[32m    Finished\x1b[0m `test` profile [unoptimized + debuginfo] target(s) in 0.25s\n",
            "\x1b[1m\x1b[32m     Running\x1b[0m unittests src/lib.rs (target/debug/deps/synthetic_answer-1)\n",
            "\x1b[1m\x1b[32m     Running\x1b[0m tests/expected.rs (target/debug/deps/expected-1)\n",
            "\x1b[1m\x1b[32m     Running\x1b[0m tests/red_base.rs (target/debug/deps/red_base-1)\n",
            "\x1b[1m\x1b[31merror\x1b[0m\x1b[1m:\x1b[0m test failed, to rerun pass `--test red_base`\n",
            "\x1b[1m\x1b[32m   Doc-tests\x1b[0m synthetic_answer\n",
            "\x1b[1m\x1b[31merror\x1b[0m\x1b[1m:\x1b[0m 1 target failed:\n",
            "    `--test red_base`\n",
        );
        // Two failed targets where stdout emits both targets before stderr emits both
        // `to rerun pass` lines and the closing list.
        let two_separated = concat!(
            "running 1 test\n",
            "test tests::x ... FAILED\n\n",
            "failures:\n\n",
            "---- tests::x stdout ----\n",
            "thread 'tests::x' (1) panicked at src/lib.rs:1:1:\n",
            "lib\n\n",
            "failures:\n",
            "    tests::x\n\n",
            "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n\n",
            "running 1 test\n",
            "test lock::free ... FAILED\n\n",
            "failures:\n\n",
            "---- lock::free stdout ----\n",
            "thread 'lock::free' (2) panicked at tests/it/a.rs:12:5:\n",
            "boom\n\n",
            "failures:\n",
            "    lock::free\n\n",
            "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n\n",
            "running 0 tests\n",
            "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
            "error: test failed, to rerun pass `-p core --lib`\n",
            "error: test failed, to rerun pass `-p core --test it`\n",
            "error: 2 targets failed:\n",
            "    `-p core --lib`\n",
            "    `-p core --test it`\n",
        );
        // Reversed stream order: stderr drains before stdout flushes.
        let reversed_stderr_first = concat!(
            "error: test failed, to rerun pass `--test red_base`\n",
            "error: 1 target failed:\n",
            "    `--test red_base`\n",
            "running 1 test\n",
            "test red_on_base ... FAILED\n\n",
            "failures:\n\n",
            "---- red_on_base stdout ----\n",
            "synthetic failure on the base\n\n",
            "failures:\n",
            "    red_on_base\n\n",
            "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
        );
        // A Vitest report: each failure header and its failure lines, then the summary.
        let vitest = concat!(
            " ❯ src/a.test.ts (2 tests | 1 failed) 4ms\n",
            "   × math > adds 2ms\n",
            "⎯⎯⎯⎯⎯⎯⎯ Failed Tests 1 ⎯⎯⎯⎯⎯⎯⎯\n\n",
            " FAIL  src/a.test.ts > math > adds\n",
            "AssertionError: expected 2 to be 3\n",
            " ❯ src/a.test.ts:5:17\n\n",
            "⎯⎯⎯⎯⎯⎯⎯⎯⎯⎯⎯[1/1]⎯\n\n",
            " Test Files  1 failed (1)\n",
            "      Tests  1 failed | 1 passed (2)\n",
        );
        let vitest_turbo = vitest
            .lines()
            .map(|line| format!("web:test: {line}\n"))
            .collect::<String>();
        let vitest_more = vitest.replace("Tests  1 failed", "Tests  2 failed");
        let vitest_no_lines = vitest.replace(
            "AssertionError: expected 2 to be 3\n ❯ src/a.test.ts:5:17\n",
            "",
        );
        // (case, command, output, expected tests as `target name`)
        let rows: [(&str, &str, &str, Option<&[&str]>); 14] = [
            (
                "a vitest report",
                "pnpm vitest run",
                vitest,
                Some(&["src/a.test.ts src/a.test.ts > math > adds"]),
            ),
            (
                "a vitest report with a turbo prefix",
                "pnpm run test:affected",
                &vitest_turbo,
                Some(&["src/a.test.ts src/a.test.ts > math > adds"]),
            ),
            (
                "a vitest summary that counts another failed test",
                "pnpm vitest run",
                &vitest_more,
                None,
            ),
            (
                "a vitest failure without its lines",
                "pnpm vitest run",
                &vitest_no_lines,
                None,
            ),
            (
                "a broad command with one package and one target",
                "cargo test --offline -p core --test it",
                &one,
                Some(&["-p core --test it lock::free"]),
            ),
            (
                "a fail-fast command that can skip a target",
                "cargo test -p core",
                &one,
                None,
            ),
            (
                "a fail-fast command over two packages",
                "cargo test -p core -p shop --test it",
                &one,
                None,
            ),
            (
                "a complete no-fail-fast run",
                "cargo test --no-fail-fast -p core",
                &two,
                Some(&["-p core --lib tests::x", "-p core --test it lock::free"]),
            ),
            (
                "separated stdout (with doc-tests and ANSI) then stderr",
                "cargo test --offline --no-fail-fast",
                separated_ci,
                Some(&["--test red_base red_on_base"]),
            ),
            (
                "two failed targets with stdout before stderr",
                "cargo test --no-fail-fast -p core",
                two_separated,
                Some(&["-p core --lib tests::x", "-p core --test it lock::free"]),
            ),
            (
                "stderr before stdout",
                "cargo test --offline --no-fail-fast",
                reversed_stderr_first,
                Some(&["--test red_base red_on_base"]),
            ),
            (
                "a failed test without its output",
                "cargo test -p core --test it",
                &no_block,
                None,
            ),
            (
                "a closing list that names another target",
                "cargo test --no-fail-fast -p core",
                &other_list,
                None,
            ),
            ("not cargo", "npm test", &one, None),
        ];
        for (case, command, output, expected) in rows {
            let got = report(command, output, &["/work".into()]).map(|tests| {
                tests
                    .iter()
                    .map(|test| format!("{} {}", test.target, test.name))
                    .collect::<Vec<_>>()
            });
            let expected =
                expected.map(|names| names.iter().map(|n| n.to_string()).collect::<Vec<_>>());
            assert_eq!(got, expected, "{case}");
        }
        // The failure lines lose the process id and the line numbers, so the same failure on
        // the base matches, and another message does not.
        let head = report("cargo test -p core --test it", &one, &[]).unwrap();
        let same = report(
            "cargo test -p core --test it",
            &one.replace("4242", "7").replace(":12:5", ":13:5"),
            &[],
        )
        .unwrap();
        let other = report(
            "cargo test -p core --test it",
            &one.replace("boom", "bang"),
            &[],
        )
        .unwrap();
        assert_eq!(head, same);
        assert_ne!(head, other);
    }
}
