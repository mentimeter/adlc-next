//! Reading `cargo nextest run` results from its structured libtest-json-plus output
//! (contract §11.1, "Rerun of failed tests by name").
//!
//! nextest writes one JSON object per line on standard output and its human report on
//! standard error. ADLC sets `NEXTEST_MESSAGE_FORMAT=libtest-json-plus` with message
//! format version 0.1 for each nextest command it runs. Each test event names the test as
//! `<package>::<binary>$<test>`, and each suite event names the package, binary and kind.
//! A failed test event carries the test's captured output in `stdout`.

use crate::test_targets::{FailedTest, FailedTests, test_name};
use adlc_ticket::program::Word;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Environment variables that ask nextest for the structured output ADLC reads.
pub(crate) const ENV: [(&str, &str); 3] = [
    ("NEXTEST_MESSAGE_FORMAT", "libtest-json-plus"),
    ("NEXTEST_MESSAGE_FORMAT_VERSION", "0.1"),
    ("NEXTEST_EXPERIMENTAL_LIBTEST_JSON", "1"),
];

/// One failed test from nextest's structured output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub test: FailedTest,
    /// The captured output of the failed test.
    pub output: String,
}

/// The test results that nextest's structured output names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Report {
    /// Failed tests in output order, each once.
    pub failed: Vec<Failure>,
    /// Tests that passed, in output order, each once.
    pub passed: Vec<FailedTest>,
    /// Whether every test of every started suite ran to its end.
    pub complete: bool,
}

/// The parsed words of a nextest command: leading assignments, program, optional toolchain
/// and the words after `nextest run`.
struct Parsed {
    words: Vec<Word>,
    start: usize,
    /// Index of the word after `nextest run`.
    args: usize,
}

fn parse(command: &str) -> Option<Parsed> {
    let words = adlc_ticket::program::words(command).ok()?;
    let start = words.iter().position(|word| !word.assignment_ok)?;
    if words[..start].iter().any(|word| {
        word.text
            .split_once('=')
            .is_some_and(|(name, _)| name.eq_ignore_ascii_case("CARGO_ALIAS_NEXTEST"))
    }) {
        return None;
    }
    let program = words.get(start)?;
    let file = Path::new(&program.text).file_name()?.to_str()?;
    if !matches!(file, "cargo" | "cargo.exe") {
        return None;
    }
    let mut at = start + 1;
    if words
        .get(at)
        .is_some_and(|word| !word.assignment_ok && word.text.starts_with('+'))
    {
        at += 1;
    }
    let nextest = words.get(at)?;
    if nextest.assignment_ok || nextest.text != "nextest" {
        return None;
    }
    at += 1;
    let run = words.get(at)?;
    if run.assignment_ok || run.text != "run" {
        return None;
    }
    at += 1;
    Some(Parsed {
        words,
        start,
        args: at,
    })
}

/// Whether `command` runs `cargo nextest run`.
pub(crate) fn is_nextest_run(command: &str) -> bool {
    parse(command).is_some()
}

/// The arguments of `command` after `cargo [toolchain] nextest run`.
pub(crate) fn run_args(command: &str) -> Option<Vec<String>> {
    let parsed = parse(command)?;
    Some(
        parsed.words[parsed.args..]
            .iter()
            .map(|word| word.text.clone())
            .collect(),
    )
}

/// Whether nextest stops after its first failure for this command. nextest stops by default;
/// `--no-fail-fast` runs every selected test.
pub(crate) fn fail_fast(command: &str) -> bool {
    run_args(command).is_none_or(|args| !args.iter().any(|arg| arg == "--no-fail-fast"))
}

/// A plain Cargo package, binary or test target name.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The target entry that Cargo's failed-test records use for a nextest binary.
fn target_of(package: &str, binary: &str, kind: &str) -> Option<String> {
    match kind {
        "lib" | "proc-macro" => Some(format!("-p {package} --lib")),
        "bin" => Some(format!("-p {package} --bin {binary}")),
        "test" => Some(format!("-p {package} --test {binary}")),
        _ => None,
    }
}

/// The nextest test instance name `<package>::<binary>$<test>`, split into its parts.
fn split_instance(name: &str) -> Option<(String, String, String)> {
    let (binary_id, test) = name.split_once('$')?;
    let (package, binary) = binary_id.split_once("::")?;
    if !valid_name(package) || !valid_name(binary) || !test_name(test) {
        return None;
    }
    Some((package.to_owned(), binary.to_owned(), test.to_owned()))
}

fn count(value: &Value, field: &str) -> Option<usize> {
    usize::try_from(value.get(field)?.as_u64()?).ok()
}

struct Suite {
    kind: String,
    test_count: usize,
    started: usize,
    ends: usize,
    passed: usize,
    failed: usize,
}

/// Parse nextest's libtest-json-plus output. `None` when the output holds no nextest events or
/// is not a coherent nextest report.
pub(crate) fn parse_output(output: &str) -> Option<Report> {
    let mut suites: BTreeMap<(String, String), Suite> = BTreeMap::new();
    let mut started: BTreeSet<String> = BTreeSet::new();
    let mut ended: BTreeSet<String> = BTreeSet::new();
    let mut per_suite_started: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut per_suite_ended: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut failed: Vec<(String, String, String, String)> = Vec::new();
    let mut passed: Vec<FailedTest> = Vec::new();
    let mut events = 0usize;

    for line in output.lines() {
        let line = line.trim_end_matches('\r').trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(kind) = value.get("type").and_then(Value::as_str) else {
            continue;
        };
        match kind {
            "suite" => {
                events += 1;
                let event = value.get("event")?.as_str()?;
                let meta = value.get("nextest")?;
                let package = meta.get("crate")?.as_str()?;
                let binary = meta.get("test_binary")?.as_str()?;
                let kind = meta.get("kind")?.as_str()?;
                if !valid_name(package) || !valid_name(binary) || !valid_name(kind) {
                    return None;
                }
                match event {
                    "started" => {
                        let test_count =
                            usize::try_from(value.get("test_count")?.as_u64()?).ok()?;
                        let entry = suites
                            .entry((package.to_owned(), binary.to_owned()))
                            .or_insert_with(|| Suite {
                                kind: kind.to_owned(),
                                test_count,
                                started: 0,
                                ends: 0,
                                passed: 0,
                                failed: 0,
                            });
                        if entry.kind != kind {
                            return None;
                        }
                        entry.test_count = entry.test_count.max(test_count);
                        entry.started += 1;
                    }
                    "ok" | "failed" => {
                        let entry = suites.get_mut(&(package.to_owned(), binary.to_owned()))?;
                        if entry.kind != kind {
                            return None;
                        }
                        entry.ends += 1;
                        entry.passed += count(&value, "passed")?;
                        entry.failed += count(&value, "failed")?;
                    }
                    _ => return None,
                }
            }
            "test" => {
                events += 1;
                let event = value.get("event")?.as_str()?;
                let name = value.get("name")?.as_str()?;
                let (package, binary, test) = split_instance(name)?;
                let suite_key = (package.clone(), binary.clone());
                let suite = suites.get(&suite_key)?;
                let target = target_of(&package, &binary, &suite.kind)?;
                let test = FailedTest { target, name: test };
                match event {
                    "started" => {
                        if !started.insert(name.to_owned()) {
                            return None;
                        }
                        per_suite_started
                            .entry(suite_key)
                            .or_default()
                            .insert(name.to_owned());
                    }
                    "ok" | "failed" | "ignored" => {
                        if !started.contains(name) || !ended.insert(name.to_owned()) {
                            return None;
                        }
                        per_suite_ended
                            .entry(suite_key)
                            .or_default()
                            .insert(name.to_owned());
                        match event {
                            "ok" if !passed.contains(&test) => passed.push(test),
                            "ok" => {}
                            "failed" => {
                                let stdout = match value.get("stdout") {
                                    Some(Value::String(text)) => text.clone(),
                                    Some(Value::Null) | None => String::new(),
                                    Some(_) => return None,
                                };
                                failed.push((name.to_owned(), test.target, test.name, stdout));
                            }
                            _ => {}
                        }
                    }
                    _ => return None,
                }
            }
            _ => {}
        }
    }
    if events == 0 || suites.is_empty() {
        return None;
    }
    let mut complete = !started.is_empty() && started == ended;
    for (key, suite) in &suites {
        if suite.started == 0 || suite.ends == 0 || suite.ends != suite.started {
            complete = false;
            continue;
        }
        let suite_started = per_suite_started.get(key).map_or(0, BTreeSet::len);
        let suite_ended = per_suite_ended.get(key).map_or(0, BTreeSet::len);
        if suite_started != suite.test_count || suite_ended != suite.test_count {
            complete = false;
        }
        let suite_failed = failed
            .iter()
            .filter(|(name, _, _, _)| {
                split_instance(name)
                    .is_some_and(|(package, binary, _)| package == key.0 && binary == key.1)
            })
            .count();
        if suite.failed != suite_failed || suite.passed > suite.test_count {
            complete = false;
        }
    }
    let mut failures = Vec::new();
    let mut seen: Vec<(String, String)> = Vec::new();
    for (_, target, name, output) in failed {
        if seen.contains(&(target.clone(), name.clone())) {
            continue;
        }
        seen.push((target.clone(), name.clone()));
        failures.push(Failure {
            test: FailedTest { target, name },
            output,
        });
    }
    Some(Report {
        failed: failures,
        passed,
        complete,
    })
}

/// Failed tests from a nextest log whose middle ADLC dropped, read from the kept parts without
/// the coherence rules of [`parse_output`]. A failed test line counts when either part holds
/// it. Its Cargo target is known only when a suite start line for the same package and binary
/// is also kept.
pub(crate) fn lenient_failed(output: &str) -> Vec<FailedTest> {
    let mut kinds: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    for line in output.lines() {
        let line = line.trim_end_matches('\r').trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str) {
            Some("suite") if value.get("event").and_then(Value::as_str) == Some("started") => {
                let Some(meta) = value.get("nextest") else {
                    continue;
                };
                let (Some(package), Some(binary), Some(kind)) = (
                    meta.get("crate").and_then(Value::as_str),
                    meta.get("test_binary").and_then(Value::as_str),
                    meta.get("kind").and_then(Value::as_str),
                ) else {
                    continue;
                };
                if valid_name(package) && valid_name(binary) && valid_name(kind) {
                    kinds.insert((package.to_owned(), binary.to_owned()), kind.to_owned());
                }
            }
            Some("test") if value.get("event").and_then(Value::as_str) == Some("failed") => {
                let Some(name) = value.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let Some((package, binary, test)) = split_instance(name) else {
                    continue;
                };
                let target = kinds
                    .get(&(package.clone(), binary.clone()))
                    .and_then(|kind| target_of(&package, &binary, kind))
                    .unwrap_or_default();
                if !failed
                    .iter()
                    .any(|entry| entry == &(target.clone(), test.clone()))
                {
                    failed.push((target, test));
                }
            }
            _ => {}
        }
    }
    failed
        .into_iter()
        .map(|(target, name)| FailedTest { target, name })
        .collect()
}

/// The failed tests of a nextest command, with whether nextest stops at its first failure.
pub(crate) fn failed_tests(command: &str, output: &str) -> Option<FailedTests> {
    if !is_nextest_run(command) {
        return None;
    }
    let report = parse_output(output)?;
    if report.failed.is_empty() {
        return None;
    }
    Some(FailedTests {
        tests: report
            .failed
            .into_iter()
            .map(|failure| failure.test)
            .collect(),
        fail_fast: fail_fast(command),
    })
}

/// Whether `output` is a complete report that names exactly `found`.
pub(crate) fn is_complete(output: &str, found: &FailedTests) -> bool {
    parse_output(output).is_some_and(|report| {
        report.complete
            && report.failed.len() == found.tests.len()
            && report
                .failed
                .iter()
                .all(|failure| found.tests.contains(&failure.test))
    })
}

/// Whether `test` passed in the complete nextest output.
pub(crate) fn test_passed(output: &str, test: &FailedTest) -> bool {
    parse_output(output).is_some_and(|report| report.complete && report.passed.contains(test))
}

/// The failure lines of each failed test in a nextest output, by target and test name.
pub(crate) fn failure_outputs(output: &str) -> Option<BTreeMap<(String, String), String>> {
    let report = parse_output(output)?;
    let mut blocks = BTreeMap::new();
    for failure in report.failed {
        if blocks
            .insert((failure.test.target, failure.test.name), failure.output)
            .is_some()
        {
            return None;
        }
    }
    Some(blocks)
}

/// Parse a Cargo target entry that the nextest reader built: `-p <pkg> --lib`,
/// `-p <pkg> --bin <name>` or `-p <pkg> --test <name>`.
fn target_parts(target: &str) -> Option<(&str, &str, Option<&str>)> {
    let words: Vec<&str> = target.split(' ').collect();
    match words.as_slice() {
        ["-p", package, "--lib"] if valid_name(package) && !package.starts_with('-') => {
            Some((package, "lib", None))
        }
        ["-p", package, "--bin", binary] if valid_name(package) && valid_name(binary) => {
            Some((package, "bin", Some(binary)))
        }
        ["-p", package, "--test", test] if valid_name(package) && valid_name(test) => {
            Some((package, "test", Some(test)))
        }
        _ => None,
    }
}

/// The nextest filterset that selects exactly `tests`.
pub(crate) fn filterset(tests: &[FailedTest]) -> Option<String> {
    if tests.is_empty() {
        return None;
    }
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for test in tests {
        if !test_name(&test.name) {
            return None;
        }
        target_parts(&test.target)?;
        match groups.iter_mut().find(|(target, _)| target == &test.target) {
            Some((_, names)) => {
                if !names.contains(&test.name) {
                    names.push(test.name.clone());
                }
            }
            None => groups.push((test.target.clone(), vec![test.name.clone()])),
        }
    }
    let mut clauses = Vec::new();
    for (target, names) in groups {
        let (package, kind, binary) = target_parts(&target)?;
        let mut clause = format!("package(={package})");
        match kind {
            "lib" => clause.push_str(" & (kind(=lib) | kind(=proc-macro))"),
            "bin" => {
                clause.push_str(&format!(" & kind(=bin) & binary(={})", binary?));
            }
            "test" => {
                clause.push_str(&format!(" & kind(=test) & binary(={})", binary?));
            }
            _ => return None,
        }
        let names = if names.len() == 1 {
            format!("test(={})", names[0])
        } else {
            format!(
                "({})",
                names
                    .iter()
                    .map(|name| format!("test(={name})"))
                    .collect::<Vec<_>>()
                    .join(" | ")
            )
        };
        clause.push_str(&format!(" & {names}"));
        clauses.push(format!("({clause})"));
    }
    Some(clauses.join(" | "))
}

/// The command that reruns only `tests` with a nextest filterset and `--no-fail-fast`.
/// Earlier filtersets, name filters and `--` tails are left out; the kept options and
/// environment assignments stay. `None` when the command has an option ADLC does not
/// know or a target a Cargo target entry does not name.
pub(crate) fn rerun_command(command: &str, tests: &[FailedTest]) -> Option<String> {
    let filter = filterset(tests)?;
    let parsed = parse(command)?;
    let mut kept: Vec<String> = Vec::new();
    for word in &parsed.words[..parsed.start] {
        let (name, value) = word.text.split_once('=')?;
        kept.push(format!("{name}={}", shell_word(value)));
    }
    for word in &parsed.words[parsed.start..parsed.args] {
        kept.push(shell_word(&word.text));
    }
    const DROP_VALUED: &[&str] = &["-E", "--filterset"];
    const VALUED: &[&str] = &[
        "-p",
        "--package",
        "-F",
        "--features",
        "--build-jobs",
        "--cargo-profile",
        "--target",
        "--target-dir",
        "-j",
        "--test-threads",
        "--jobs",
        "--retries",
        "--flaky-result",
        "--max-fail",
        "--no-tests",
        "--color",
        "--failure-output",
        "--success-output",
        "--status-level",
        "--final-status-level",
        "--show-progress",
        "--max-progress-running",
        "--cargo-message-format",
        "--config-file",
        "--user-config-file",
        "--tool-config-file",
        "-P",
        "--profile",
        "--manifest-path",
        "--test",
        "--bin",
        "--example",
        "--bench",
        "--partition",
        "--platform-filter",
    ];
    const FLAGS: &[&str] = &[
        "--workspace",
        "--all",
        "--offline",
        "--locked",
        "--frozen",
        "--all-features",
        "--no-default-features",
        "--release",
        "-r",
        "-v",
        "--verbose",
        "--no-pager",
        "--no-capture",
        "--no-output-indent",
        "--no-input-handler",
        "--override-version-check",
        "--cargo-quiet",
        "--cargo-verbose",
        "--ignore-rust-version",
        "--future-incompat-report",
        "--lib",
        "--bins",
        "--tests",
        "--examples",
        "--benches",
        "--all-targets",
        "--ignore-default-filter",
    ];
    let mut at = parsed.args;
    while let Some(word) = parsed.words.get(at) {
        at += 1;
        let arg = word.text.as_str();
        if arg == "--" {
            break;
        }
        if DROP_VALUED.contains(&arg) {
            parsed.words.get(at)?;
            at += 1;
            continue;
        }
        if arg.starts_with("--filterset=") {
            continue;
        }
        if matches!(arg, "--fail-fast" | "--no-fail-fast" | "--ff" | "--nff") {
            continue;
        }
        if let Some((flag, value)) = arg.split_once('=') {
            if VALUED.contains(&flag) {
                if value.is_empty() || value.contains('\'') {
                    return None;
                }
                kept.push(format!("{flag}={}", shell_word(value)));
            } else if FLAGS.contains(&flag) {
                kept.push(shell_word(arg));
            } else {
                return None;
            }
            continue;
        }
        if VALUED.contains(&arg) {
            let value = parsed.words.get(at)?;
            if value.assignment_ok || value.text.contains('\'') {
                return None;
            }
            kept.push(shell_word(arg));
            kept.push(shell_word(&value.text));
            at += 1;
            continue;
        }
        if FLAGS.contains(&arg) || (arg.starts_with("-p") && arg.len() > 2 && !arg.contains('\'')) {
            kept.push(shell_word(arg));
            continue;
        }
        if !arg.starts_with('-') {
            // An earlier test name filter: replace it with the exact filterset.
            continue;
        }
        return None;
    }
    kept.push("--no-fail-fast".into());
    kept.push("-E".into());
    kept.push(shell_word(&filter));
    let rerun = kept.join(" ");
    adlc_ticket::program::words(&rerun).ok()?;
    Some(rerun)
}

/// One shell word for a command that ADLC builds.
fn shell_word(text: &str) -> String {
    crate::test_targets::shell_word(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(target: &str, name: &str) -> FailedTest {
        FailedTest {
            target: target.into(),
            name: name.into(),
        }
    }

    /// One nextest libtest-json-plus report with a lib test and an integration test failing.
    fn sample() -> String {
        [
            r#"{"type":"suite","event":"started","test_count":2,"nextest":{"crate":"demo","test_binary":"demo","kind":"lib"}}"#,
            r#"{"type":"test","event":"started","name":"demo::demo$lib_ok"}"#,
            r#"{"type":"test","event":"started","name":"demo::demo$lib_fail"}"#,
            r#"{"type":"test","event":"ok","name":"demo::demo$lib_ok","exec_time":0.1}"#,
            r#"{"type":"test","event":"failed","name":"demo::demo$lib_fail","exec_time":0.2,"stdout":"panic at src/lib.rs:1:2"}"#,
            r#"{"type":"suite","event":"failed","passed":1,"failed":1,"ignored":0,"measured":0,"filtered_out":0,"exec_time":0.3,"nextest":{"crate":"demo","test_binary":"demo","kind":"lib"}}"#,
            r#"{"type":"suite","event":"started","test_count":1,"nextest":{"crate":"demo","test_binary":"it","kind":"test"}}"#,
            r#"{"type":"test","event":"started","name":"demo::it$it_fail"}"#,
            r#"{"type":"test","event":"failed","name":"demo::it$it_fail","exec_time":0.2,"stdout":"it failed"}"#,
            r#"{"type":"suite","event":"failed","passed":0,"failed":1,"ignored":0,"measured":0,"filtered_out":0,"exec_time":0.2,"nextest":{"crate":"demo","test_binary":"it","kind":"test"}}"#,
        ]
        .join("\n")
    }

    #[test]
    fn a_nextest_report_names_each_failed_test_by_package_binary_and_name() {
        let report = parse_output(&sample()).expect("a nextest report");
        assert!(report.complete);
        assert_eq!(
            report.failed.iter().map(|f| &f.test).collect::<Vec<_>>(),
            [
                &failed("-p demo --lib", "lib_fail"),
                &failed("-p demo --test it", "it_fail"),
            ]
        );
        assert_eq!(
            report.passed,
            [FailedTest {
                target: "-p demo --lib".into(),
                name: "lib_ok".into(),
            }]
        );
        let found = failed_tests("cargo nextest run --offline", &sample()).unwrap();
        assert_eq!(
            found.tests,
            [
                failed("-p demo --lib", "lib_fail"),
                failed("-p demo --test it", "it_fail")
            ]
        );
        assert!(found.fail_fast);
        let found = failed_tests("cargo nextest run --offline --no-fail-fast", &sample()).unwrap();
        assert!(!found.fail_fast);
        assert_eq!(
            failure_outputs(&sample())
                .unwrap()
                .get(&("-p demo --test it".into(), "it_fail".into()))
                .map(String::as_str),
            Some("it failed")
        );
        // A truncated fail-fast run has missing ends, so it is not a complete report.
        let truncated = sample()
            .lines()
            .filter(|line| !line.contains("demo::demo$lib_ok"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!parse_output(&truncated).unwrap().complete);
        // Human output names no test.
        assert_eq!(
            failed_tests("cargo nextest run", "FAIL demo it_fail\n"),
            None
        );
    }

    #[test]
    fn a_nextest_rerun_selects_the_failed_tests_with_a_filterset() {
        let tests = [
            failed("-p demo --lib", "lib::one"),
            failed("-p demo --test it", "two"),
            failed("-p demo --lib", "lib::two"),
        ];
        assert_eq!(
            filterset(&tests).as_deref(),
            Some(
                "(package(=demo) & (kind(=lib) | kind(=proc-macro)) & (test(=lib::one) | test(=lib::two))) | (package(=demo) & kind(=test) & binary(=it) & test(=two))"
            )
        );
        let rows = [
            (
                "cargo nextest run --offline -p demo",
                "cargo nextest run --offline -p demo --no-fail-fast -E '(package(=demo) & kind(=test) & binary(=it) & test(=two))'",
            ),
            (
                "MODE=fast cargo +stable nextest run --package demo --features 'a b' -E 'old()' -- old_filter --nocapture",
                "MODE=fast cargo +stable nextest run --package demo --features 'a b' --no-fail-fast -E '(package(=demo) & kind(=test) & binary(=it) & test(=two))'",
            ),
            (
                "cargo nextest run --offline -p demo -- --exact old",
                "cargo nextest run --offline -p demo --no-fail-fast -E '(package(=demo) & kind(=test) & binary(=it) & test(=two))'",
            ),
        ];
        for (command, expected) in rows {
            assert_eq!(
                rerun_command(command, &[failed("-p demo --test it", "two")]).as_deref(),
                Some(expected),
                "{command}"
            );
        }
        assert_eq!(
            rerun_command(
                "cargo nextest run --unknown",
                &[failed("-p demo --test it", "two")]
            ),
            None
        );
        assert_eq!(
            rerun_command(
                "cargo nextest run",
                &[failed("-p demo --test bad name", "two")]
            ),
            None
        );
    }

    #[test]
    fn a_lenient_report_reads_a_failure_from_the_last_kept_part() {
        let output = [
            r#"{"type":"suite","event":"started","test_count":2,"nextest":{"crate":"demo","test_binary":"demo","kind":"lib"}}"#,
            "middle of the log that ADLC dropped",
            r#"{"type":"test","event":"failed","name":"demo::demo$lib_fail","exec_time":0.2,"stdout":"panic"}"#,
        ]
        .join("\n");
        assert_eq!(
            lenient_failed(&output),
            [failed("-p demo --lib", "lib_fail")]
        );
    }

    #[test]
    fn a_lenient_report_leaves_the_target_empty_without_the_suite_start() {
        let output = [
            "middle of the log that ADLC dropped",
            r#"{"type":"test","event":"failed","name":"demo::demo$lib_fail","exec_time":0.2,"stdout":"panic"}"#,
        ]
        .join("\n");
        assert_eq!(lenient_failed(&output), [failed("", "lib_fail")]);
    }
}
