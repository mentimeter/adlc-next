//! Per-file base results for `base-proof` (contract §6, "`base-proof`: outcomes", §9.2
//! "Base proof evidence").
//!
//! A runner attributes a result to a changed test file only when its command narrowed to
//! that file, or when its output names the file. Otherwise the file stays `unknown` and only
//! the command-level exit code is known.
use crate::command::Exit;
use crate::test_targets;
use std::collections::{BTreeMap, BTreeSet};

/// The label of a changed test file that passes on the base and is not proof.
pub(crate) const NOT_PROOF: &str = "passes on base, not proof";
/// The label of a renamed test file whose tests all moved unchanged and pass at its old
/// path on the base (contract §6, "`base-proof`: outcomes").
pub(crate) const MOVED_NOT_PROOF: &str = "moved, passes on base, not proof";

/// The result of Run A on one changed test file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BaseFileStatus {
    Passes,
    Fails,
    Unknown,
}

impl BaseFileStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Passes => "passes",
            Self::Fails => "fails",
            Self::Unknown => "unknown",
        }
    }
}

/// How Run B failed on one changed test file (contract §6, "`base-proof`: outcomes";
/// §9.2, "Base proof evidence").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunBFailure {
    /// The runner reported a failed test in the file.
    TestFailure,
    /// The output confirms a build or load failure for the file.
    BuildFailure,
    /// The command failed on the file without either sign.
    Unexplained,
}

impl RunBFailure {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::TestFailure => "test-failure",
            Self::BuildFailure => "build-failure",
            Self::Unexplained => "unexplained",
        }
    }
}

/// The facts of a renamed test file whose old path was tried on the base (contract §6,
/// "`base-proof`: outcomes"; §9.2, "Base proof evidence").
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RenameFacts {
    /// The old path of the file at the base.
    pub(crate) from: String,
    /// How many tests of the new file match a test of the old file by normalised body.
    pub(crate) matched: usize,
    /// Why the old path could not be used to show the tests pass on the base.
    pub(crate) reason: Option<&'static str>,
}

/// One changed test file's base result and the `Done when` lines its tests name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileResult {
    pub(crate) path: String,
    pub(crate) result: BaseFileStatus,
    pub(crate) done_when: Vec<usize>,
    pub(crate) label: Option<&'static str>,
    /// How Run B failed on the file, when Run B attributed a failure to it.
    pub(crate) run_b_failure: Option<RunBFailure>,
    /// The rename facts, when the file is a git rename of a base test file and Run B
    /// failed it by a build or load failure.
    pub(crate) rename: Option<RenameFacts>,
}

/// One Run A command that ran, with its output when the log is whole.
pub(crate) struct CommandRun {
    /// The place of the command among the Run A commands.
    pub(crate) index: usize,
    pub(crate) command: String,
    pub(crate) exit: Exit,
    pub(crate) ran_tests: bool,
    pub(crate) output: String,
}

/// The changed test files one resolved command covers, and whether the runner form
/// selected them.
#[derive(Clone, Debug)]
pub(crate) struct CommandFiles {
    pub(crate) files: Vec<String>,
    pub(crate) narrowed: bool,
}

/// The base result of each changed test file from the Run A commands that ran.
pub(crate) fn attribute(
    tests: &[String],
    runs: &[CommandRun],
    mapping: &[CommandFiles],
) -> Vec<FileResult> {
    let mut results: BTreeMap<&str, BaseFileStatus> = tests
        .iter()
        .map(|path| (path.as_str(), BaseFileStatus::Unknown))
        .collect();
    for run in runs {
        let Some(covered) = mapping.get(run.index) else {
            continue;
        };
        if covered.files.is_empty() {
            continue;
        }
        match run.exit {
            Exit::Code(0) => {
                if covered.narrowed && run.ran_tests {
                    for file in &covered.files {
                        set(&mut results, file, BaseFileStatus::Passes);
                    }
                } else if let Some(passed) = passed_files(&run.output) {
                    for file in &covered.files {
                        if passed.contains(&normalize(file)) {
                            set(&mut results, file, BaseFileStatus::Passes);
                        }
                    }
                }
            }
            Exit::Code(_) => {
                let failed = failed_files(&run.command, &run.output, &covered.files);
                if failed.is_empty() {
                    if covered.narrowed && covered.files.len() == 1 {
                        set(&mut results, &covered.files[0], BaseFileStatus::Fails);
                    }
                } else {
                    for file in failed {
                        set(&mut results, &file, BaseFileStatus::Fails);
                    }
                }
            }
            Exit::TimedOut | Exit::Signal => {}
        }
    }
    tests
        .iter()
        .map(|path| FileResult {
            path: path.clone(),
            result: results
                .get(path.as_str())
                .copied()
                .unwrap_or(BaseFileStatus::Unknown),
            done_when: Vec::new(),
            label: None,
            run_b_failure: None,
            rename: None,
        })
        .collect()
}

/// The base result of each changed test file when a cached, passing Run A is reused.
pub(crate) fn cached(
    tests: &[String],
    ran_tests: bool,
    mapping: &[CommandFiles],
) -> Vec<FileResult> {
    let mut passed: BTreeSet<String> = BTreeSet::new();
    if ran_tests {
        for entry in mapping {
            if entry.narrowed {
                passed.extend(entry.files.iter().cloned());
            }
        }
    }
    tests
        .iter()
        .map(|path| FileResult {
            path: path.clone(),
            result: if passed.contains(path) {
                BaseFileStatus::Passes
            } else {
                BaseFileStatus::Unknown
            },
            done_when: Vec::new(),
            label: None,
            run_b_failure: None,
            rename: None,
        })
        .collect()
}

fn set(results: &mut BTreeMap<&str, BaseFileStatus>, path: &str, next: BaseFileStatus) {
    let Some(current) = results.get_mut(path) else {
        return;
    };
    *current = match (*current, next) {
        (BaseFileStatus::Fails, _) | (_, BaseFileStatus::Fails) => BaseFileStatus::Fails,
        (BaseFileStatus::Passes, _) | (_, BaseFileStatus::Passes) => BaseFileStatus::Passes,
        _ => BaseFileStatus::Unknown,
    };
}

fn normalize(file: &str) -> String {
    let file = file.replace('\\', "/");
    file.strip_prefix("./").unwrap_or(&file).to_owned()
}

/// The changed test files of a failed command that its output names.
pub(crate) fn failed_files(command: &str, output: &str, covered: &[String]) -> BTreeSet<String> {
    let mut failed = BTreeSet::new();
    let covered_set: BTreeSet<String> = covered.iter().map(|file| normalize(file)).collect();
    if let Some(files) = crate::mutation::test_report::failed_files(output) {
        for test in files {
            let file = normalize(&test.file);
            if covered_set.contains(&file) {
                failed.insert(file);
            }
        }
    }
    let mut tests: Vec<test_targets::FailedTest> = Vec::new();
    if let Some(found) = test_targets::cargo_identified_failed_tests(command, output)
        .or_else(|| test_targets::cargo_failed_tests(command, output))
    {
        tests.extend(found.tests);
    } else if crate::nextest::is_nextest_run(command)
        && let Some(report) = crate::nextest::parse_output(output)
    {
        tests.extend(report.failed.into_iter().map(|failure| failure.test));
    }
    for test in tests {
        if let Some(target) = test.integration_target() {
            for file in covered {
                if test_targets::target_of(file).is_some_and(|(_, name)| name == target) {
                    failed.insert(normalize(file));
                }
            }
        }
    }
    failed
}

fn passed_files(output: &str) -> Option<BTreeSet<String>> {
    let files = crate::mutation::test_report::passed_files(output)?;
    Some(
        files
            .into_iter()
            .map(|file| normalize(&file.file))
            .collect(),
    )
}

/// The comment part of one line of a test file, or empty when the line has no comment.
fn comment_part(line: &str) -> &str {
    let trimmed = line.trim_start();
    for marker in ["//", "/*", "<!--", "*", "#", "--", ";"] {
        if trimmed.starts_with(marker) {
            return trimmed;
        }
    }
    for marker in ["//", "/*", "<!--"] {
        if let Some(at) = line.find(marker) {
            return &line[at..];
        }
    }
    for marker in ["#", "--", ";"] {
        if let Some(at) = line.find(&format!(" {marker}")) {
            return &line[at + 1..];
        }
    }
    ""
}

/// The `Done when` line numbers that a changed test file names in comment lines, such as
/// `// Done when 2` or `# Done when: 2`. Numbers outside `1..=count` are ignored.
pub(crate) fn named_done_when(text: &str, count: usize) -> Vec<usize> {
    let mut lines = BTreeSet::new();
    for raw in text.lines() {
        let line = comment_part(raw);
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let Some(at) = lower.find("done when") else {
            continue;
        };
        let mut rest = line[at + "done when".len()..].trim_start();
        loop {
            let lower_rest = rest.to_ascii_lowercase();
            if let Some(after) = rest.strip_prefix(':') {
                rest = after.trim_start();
            } else if let Some(after) = rest.strip_prefix('#') {
                rest = after.trim_start();
            } else if lower_rest.starts_with("line") {
                rest = rest[4..].trim_start();
            } else {
                break;
            }
        }
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0
            && let Ok(number) = rest[..digits].parse::<usize>()
            && number >= 1
            && number <= count
        {
            lines.insert(number);
        }
    }
    lines.into_iter().collect()
}

/// Record how Run B failed on each changed test file that it attributes a failure to, and
/// return those files for the `passes on base, not proof` label.
pub(crate) fn record_run_b(
    results: &mut [FileResult],
    runs: &[CommandRun],
    mapping: &[CommandFiles],
) -> BTreeSet<String> {
    let mut kinds: BTreeMap<String, RunBFailure> = BTreeMap::new();
    for run in runs {
        if !matches!(run.exit, Exit::Code(code) if code != 0) {
            continue;
        }
        let Some(covered) = mapping.get(run.index) else {
            continue;
        };
        if covered.files.is_empty() {
            continue;
        }
        let files: Vec<String> = covered.files.iter().map(|file| normalize(file)).collect();
        let reported = failed_files(&run.command, &run.output, &covered.files);
        for file in &reported {
            record(&mut kinds, file, RunBFailure::TestFailure);
        }
        let build = crate::mutation::test_report::confirms_build_or_load_failure(&run.output);
        if build {
            let mut attributed: Vec<String> = files
                .iter()
                .filter(|file| output_names_file(&run.output, file))
                .cloned()
                .collect();
            if attributed.is_empty() && covered.narrowed && files.len() == 1 {
                attributed.push(files[0].clone());
            }
            for file in attributed {
                if !reported.contains(&file) {
                    record(&mut kinds, &file, RunBFailure::BuildFailure);
                }
            }
        }
        if reported.is_empty() && !build && covered.narrowed && files.len() == 1 {
            record(&mut kinds, &files[0], RunBFailure::Unexplained);
        }
    }
    for entry in results.iter_mut() {
        entry.run_b_failure = kinds.get(&normalize(&entry.path)).copied();
    }
    kinds.into_keys().collect()
}

fn record(kinds: &mut BTreeMap<String, RunBFailure>, file: &str, next: RunBFailure) {
    let current = kinds.get(file).copied();
    let merged = match (current, next) {
        (Some(RunBFailure::TestFailure), _) | (_, RunBFailure::TestFailure) => {
            RunBFailure::TestFailure
        }
        (Some(RunBFailure::BuildFailure), _) | (_, RunBFailure::BuildFailure) => {
            RunBFailure::BuildFailure
        }
        _ => RunBFailure::Unexplained,
    };
    kinds.insert(file.to_owned(), merged);
}

/// Whether the output names `file`, which is already normalized, as a path token.
fn output_names_file(output: &str, file: &str) -> bool {
    output.lines().any(|raw| {
        let line = crate::mutation::test_report::strip_csi(raw).replace('\\', "/");
        line.split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | ')' | '[' | ']' | ',' | ';' | '"' | '\'' | '`' | '<' | '>'
                )
        })
        .any(|token| {
            let token = token.strip_prefix("./").unwrap_or(token);
            token.match_indices(file).any(|(at, _)| {
                let before = at == 0 || token[..at].ends_with('/');
                let after = &token[at + file.len()..];
                before && (after.is_empty() || after.starts_with(':'))
            })
        })
    })
}

/// Marks each passing file that is not proven by a Run B failure, when Run B attributed one.
pub(crate) fn label_not_proof(results: &mut [FileResult], failing: &BTreeSet<String>) {
    if failing.is_empty() {
        return;
    }
    for entry in results {
        if entry.result == BaseFileStatus::Passes
            && !failing.contains(&normalize(&entry.path))
            && entry.label.is_none()
        {
            entry.label = Some(NOT_PROOF);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(path: &str) -> FileResult {
        FileResult {
            path: path.into(),
            result: BaseFileStatus::Unknown,
            done_when: Vec::new(),
            label: None,
            run_b_failure: None,
            rename: None,
        }
    }

    fn run(output: &str) -> CommandRun {
        CommandRun {
            index: 0,
            command: "cargo test --offline --quiet".into(),
            exit: Exit::Code(101),
            ran_tests: false,
            output: output.into(),
        }
    }

    struct Row<'a> {
        name: &'a str,
        covered: &'a [&'a str],
        narrowed: bool,
        output: &'a str,
        expected: &'a [(&'a str, Option<&'a str>)],
    }

    /// Each row: a Run B command, its covered files, and the failure kind per file.
    #[test]
    fn run_b_failures_are_recorded_per_attributed_file() {
        let report = "RUN  v3.2.4\nFailed Tests 1\nFAIL  tests/a.test.ts > fails\nAssertionError: unequal\nTest Files  1 failed (2)\nTests  1 failed (2)";
        let compile = "error[E0433]: failed to resolve: use of undeclared crate or module `new_api`\n  --> tests/b.rs:2:5\nerror: could not compile `synthetic` (test `it`) due to 1 previous error\n";
        let load = "FAIL tests/b.test.ts [ tests/b.test.ts ]\nError: Failed to resolve import \"../src/new\"\n Test Files  1 failed (2)\n      Tests  no tests\n";
        let rows = [
            Row {
                name: "reported test failure names one file",
                covered: &["tests/a.test.ts", "tests/b.test.ts"],
                narrowed: true,
                output: report,
                expected: &[
                    ("tests/a.test.ts", Some("test-failure")),
                    ("tests/b.test.ts", None),
                ],
            },
            Row {
                name: "build diagnostic names one file of a multi-file command",
                covered: &["tests/a.rs", "tests/b.rs"],
                narrowed: true,
                output: compile,
                expected: &[("tests/a.rs", None), ("tests/b.rs", Some("build-failure"))],
            },
            Row {
                name: "load failure names one file",
                covered: &["tests/a.test.ts", "tests/b.test.ts"],
                narrowed: true,
                output: load,
                expected: &[
                    ("tests/a.test.ts", None),
                    ("tests/b.test.ts", Some("build-failure")),
                ],
            },
            Row {
                name: "narrowed single file has build-failure without a path",
                covered: &["tests/new.rs"],
                narrowed: true,
                output: "error: could not compile `synthetic` (test `new`) due to 1 previous error\n",
                expected: &[("tests/new.rs", Some("build-failure"))],
            },
            Row {
                name: "narrowed single file has unexplained failure",
                covered: &["tests/new.rs"],
                narrowed: true,
                output: "fatal: synthetic startup failed\n",
                expected: &[("tests/new.rs", Some("unexplained"))],
            },
            Row {
                name: "unattributed multi-file failure records no kind",
                covered: &["tests/a.rs", "tests/b.rs"],
                narrowed: true,
                output: "fatal: synthetic startup failed\n",
                expected: &[("tests/a.rs", None), ("tests/b.rs", None)],
            },
            Row {
                name: "unattributed non-narrowed failure records no kind",
                covered: &["tests/a.rs"],
                narrowed: false,
                output: "fatal: synthetic startup failed\n",
                expected: &[("tests/a.rs", None)],
            },
        ];
        for row in rows {
            let mut results: Vec<FileResult> =
                row.covered.iter().map(|path| result(path)).collect();
            let mapping = vec![CommandFiles {
                files: row.covered.iter().map(|file| (*file).to_owned()).collect(),
                narrowed: row.narrowed,
            }];
            let runs = vec![run(row.output)];
            let failed = record_run_b(&mut results, &runs, &mapping);
            for (path, kind) in row.expected {
                let entry = results.iter().find(|entry| entry.path == *path).unwrap();
                assert_eq!(
                    entry.run_b_failure.map(RunBFailure::as_str),
                    *kind,
                    "{}: {path}",
                    row.name
                );
                assert_eq!(
                    failed.contains(*path),
                    kind.is_some(),
                    "{}: {path}",
                    row.name
                );
            }
        }
    }
}
