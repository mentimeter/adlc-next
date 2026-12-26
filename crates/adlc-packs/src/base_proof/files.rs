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

/// One changed test file's base result and the `Done when` lines its tests name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileResult {
    pub(crate) path: String,
    pub(crate) result: BaseFileStatus,
    pub(crate) done_when: Vec<usize>,
    pub(crate) label: Option<&'static str>,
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

/// The changed test files of the commands that failed in a Run B.
pub(crate) fn failed_in(runs: &[CommandRun], mapping: &[CommandFiles]) -> BTreeSet<String> {
    let mut failed = BTreeSet::new();
    for run in runs {
        if matches!(run.exit, Exit::Code(0) | Exit::TimedOut | Exit::Signal) {
            continue;
        }
        let Some(covered) = mapping.get(run.index) else {
            continue;
        };
        let named = failed_files(&run.command, &run.output, &covered.files);
        if !named.is_empty() {
            failed.extend(named);
        } else if covered.narrowed && covered.files.len() == 1 {
            failed.insert(normalize(&covered.files[0]));
        }
    }
    failed
}

/// Marks each passing file that is not proven by a Run B failure, when Run B attributed one.
pub(crate) fn label_not_proof(results: &mut [FileResult], failing: &BTreeSet<String>) {
    if failing.is_empty() {
        return;
    }
    for entry in results {
        if entry.result == BaseFileStatus::Passes && !failing.contains(&normalize(&entry.path)) {
            entry.label = Some(NOT_PROOF);
        }
    }
}
