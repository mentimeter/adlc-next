//! Conservative evidence from this command's output, never saved result files.
use std::collections::BTreeSet;

pub(super) fn reports_passing_test(output: &str) -> bool {
    output.lines().map(strip_csi).any(|line| {
        let line = line.trim();
        line.strip_prefix("Tests ")
            .or_else(|| line.strip_prefix("Tests:"))
            .is_some_and(|summary| {
                let mut words = summary.split_whitespace();
                words
                    .next()
                    .and_then(|count| count.parse::<u64>().ok())
                    .is_some_and(|count| count > 0)
                    && words
                        .next()
                        .is_some_and(|status| matches!(status, "passed" | "passed,"))
            })
    })
}

/// Line starts that a test runner or its build prints once it has started: Cargo and
/// libtest, vitest, Jest, Node's test runner and TAP, pytest and Go.
const RUNNER_STARTS: [&str; 26] = [
    "Compiling ",
    "Running ",
    "Doc-tests ",
    "running ",
    "test result:",
    "error[E",
    "error: could not compile",
    "RUN  v",
    "Test Files ",
    "Tests ",
    "Test Suites:",
    "Tests:",
    "PASS ",
    "FAIL ",
    "✓ ",
    "× ",
    "● ",
    "TAP version",
    "ok ",
    "not ok ",
    "# tests ",
    "ℹ tests ",
    "✔ ",
    "✖ ",
    "=== RUN",
    "--- FAIL",
];

/// Whether `output` shows any sign that a test runner started, such as its build, a test
/// line or a summary. It errs towards yes: only output with no such sign at all, such as
/// a package manager or shell error alone, gives false.
pub(crate) fn shows_test_run(output: &str) -> bool {
    output.lines().map(strip_csi).any(|line| {
        let line = line.trim();
        RUNNER_STARTS.iter().any(|start| line.starts_with(start))
            || line.contains("test session starts")
            || line
                .split_whitespace()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|pair| {
                    pair[0].parse::<u64>().is_ok()
                        && matches!(
                            pair[1].trim_end_matches([',', '.', ';']),
                            "passed" | "failed" | "test" | "tests" | "error" | "errors"
                        )
                })
    }) || reports_failed_test(output)
        || reports_passing_test(output)
}

pub(crate) fn reports_failed_test(output: &str) -> bool {
    let lines = output.lines().collect::<Vec<_>>();
    // libtest reports assertion failures separately from compiler diagnostics.
    if lines.iter().any(|line| {
        line.strip_prefix("test result: FAILED. ")
            .and_then(|summary| summary.split("; ").nth(1))
            .and_then(|count| count.strip_suffix(" failed"))
            .and_then(|count| count.parse::<u64>().ok())
            .is_some_and(|count| count > 0)
    }) {
        return true;
    }
    // Node's spec reporter: require an assertion in a reported test, not an
    // import/syntax failure or an AssertionError printed outside a test report.
    if lines.windows(3).any(|report| {
        report[0].starts_with("test at ")
            && report[1].starts_with("✖ ")
            && report[2].starts_with("  AssertionError [ERR_ASSERTION]:")
    }) {
        return true;
    }
    // A TAP `not ok` alone also covers build/import errors. Only accept Node's
    // assertion diagnostic in a complete top-level failing test record.
    for (index, line) in lines.iter().enumerate() {
        if !line.starts_with("not ok ") || lines.get(index + 1) != Some(&"  ---") {
            continue;
        }
        let diagnostic = &lines[index + 2..];
        let Some(end) = diagnostic.iter().position(|line| *line == "  ...") else {
            continue;
        };
        let diagnostic = &diagnostic[..end];
        if diagnostic.contains(&"  failureType: 'testCodeFailure'")
            && diagnostic.contains(&"  code: 'ERR_ASSERTION'")
        {
            return true;
        }
    }
    vitest_failed(&lines)
        || jest_failed(&lines)
        || pytest_counts(&lines).is_some_and(|c| c.failed > 0)
}

/// Whether `output` is a pytest report whose tests did not run because of collection,
/// import or setup errors: its last line counts errors and no failed test. Such a run proves
/// no kill (contract §6, "Mutation: outcomes").
pub(crate) fn reports_load_failure(output: &str) -> bool {
    let lines = output.lines().collect::<Vec<_>>();
    pytest_counts(&lines).is_some_and(|counts| counts.failed == 0 && counts.errors > 0)
}

/// Whether `output` confirms that a build or load failed before a test in the file could
/// fail. A reported test failure wins over this check.
pub(crate) fn confirms_build_or_load_failure(output: &str) -> bool {
    if reports_load_failure(output) {
        return true;
    }
    let lines: Vec<String> = output.lines().map(strip_csi).collect();
    let vitest_suite_failed = lines
        .iter()
        .any(|line| line.trim().starts_with("Test Files ") && line.contains("failed"))
        && !reports_failed_test(output);
    vitest_suite_failed
        || lines.iter().any(|raw| {
            let line = raw.trim();
            line.starts_with("error[E")
                || line.starts_with("error: could not compile")
                || line.starts_with("error: aborting due to")
                || line.starts_with("error: failed to compile")
                || line.starts_with("error: linking with")
                || line.contains("Failed Suites ")
                || (line.starts_with("Type Errors ") && line.contains("failed"))
                || line.contains("[build failed]")
                || line.contains("An error occurred while loading")
                || line.contains("cannot load such file")
                || line.contains("LoadError")
                || line.contains("ModuleNotFoundError")
                || line.contains("ImportError")
                || line.contains("ERR_MODULE_NOT_FOUND")
                || LOAD_ERRORS.iter().any(|error| line.contains(error))
                || JEST_LOAD_ERRORS.iter().any(|error| line.contains(error))
        })
}

/// The counts of the summary line of pytest.
struct PytestCounts {
    failed: u64,
    errors: u64,
}

/// The counts of the last non-empty line when it is the summary line of pytest, such as
/// `==== 1 failed, 2 passed in 0.12s ====` or `1 error in 0.05s`. Every part must be a count
/// and an outcome word of pytest, and the line must end with the time of the run.
fn pytest_counts(lines: &[&str]) -> Option<PytestCounts> {
    let last = lines
        .iter()
        .map(|line| strip_csi(line))
        .rfind(|line| !line.trim().is_empty())?;
    let line = last.trim().trim_matches('=').trim();
    let (parts, time) = line.rsplit_once(" in ")?;
    let time = time.split(" (").next().unwrap_or(time);
    time.strip_suffix('s')?.parse::<f64>().ok()?;
    let mut counts = PytestCounts {
        failed: 0,
        errors: 0,
    };
    for part in parts.split(", ") {
        let (count, word) = part.split_once(' ')?;
        let count = count.parse::<u64>().ok()?;
        match word {
            "failed" => counts.failed += count,
            "error" | "errors" => counts.errors += count,
            "passed" | "skipped" | "deselected" | "xfailed" | "xpassed" | "warning"
            | "warnings" | "rerun" => {}
            _ => return None,
        }
    }
    Some(counts)
}

/// Load, syntax and transform diagnostics. Any of them anywhere in the output means
/// that a file may not have loaded, so the report proves no kill.
const LOAD_ERRORS: [&str; 12] = [
    "Transform failed",
    "Failed to fetch dynamically imported module",
    "error loading dynamically imported module",
    "Importing a module script failed",
    "Unknown file extension",
    "SyntaxError",
    "Failed to load url",
    "Failed to resolve import",
    "Cannot find module",
    "Failed to parse source",
    "Parse failure",
    ": ERROR: ",
];

/// Errors other than an assertion that a failed test may show. They are thrown by code
/// that ran, so they count only with a stack frame in the failed test's own file.
const THROWN_ERRORS: [&str; 4] = [
    "TypeError:",
    "ReferenceError:",
    "RangeError:",
    "TestingLibraryElementError:",
];

/// A line that a package manager or Node prints before the runner's own output: an npm
/// or pnpm script line, a yarn 1 script line, or a Node warning. A line with any word of
/// a test report is never one.
fn harmless_preamble(line: &str) -> bool {
    let known = line.starts_with("> ")
        || line.starts_with("$ ")
        || line
            .strip_prefix("yarn run v")
            .is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()))
        || line.strip_prefix("(node:").is_some_and(|rest| {
            rest.split_once(") ").is_some_and(|(pid, warning)| {
                !pid.is_empty()
                    && pid.chars().all(|c| c.is_ascii_digit())
                    && warning.contains("Warning: ")
            })
        })
        || line.starts_with("(Use `node --trace-");
    known
        && ![
            "RUN", "FAIL", "PASS", "Test", "Failed", "Error", "✓", "×", "❯", "●", "⎯",
        ]
        .iter()
        .any(|word| line.contains(word))
}

/// True when `frames`, the stack lines after a diagnostic, hold a frame in `file`.
fn frame_in(frames: &[String], file: &str, marker: &str) -> bool {
    frames.iter().any(|line| {
        let Some(frame) = line.trim().strip_prefix(marker) else {
            return false;
        };
        let place = frame
            .strip_suffix(')')
            .and_then(|frame| frame.rsplit_once('('))
            .map_or_else(
                || frame.rsplit(' ').next().unwrap_or(frame),
                |(_, place)| place,
            );
        place
            .strip_prefix(file)
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

fn vitest_failed(lines: &[&str]) -> bool {
    let lines = lines.iter().map(|line| strip_csi(line)).collect::<Vec<_>>();
    if lines
        .iter()
        .filter(|line| line.trim().starts_with("RUN  v"))
        .count()
        != 1
        || !lines
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .take_while(|line| !line.starts_with("RUN  v"))
            .all(harmless_preamble)
        || lines.iter().any(|line| {
            let line = line.trim();
            line.contains("Failed Suites ")
                || line.starts_with("Errors ")
                || (line.starts_with("Type Errors ") && line.contains("failed"))
                || LOAD_ERRORS.iter().any(|error| line.contains(error))
        })
    {
        return false;
    }
    let Some((index, summary)) = lines
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, line)| line.trim().strip_prefix("Tests ").map(|s| (index, s)))
    else {
        return false;
    };
    if !lines[..index]
        .iter()
        .any(|line| line.trim().starts_with("Test Files "))
    {
        return false;
    }
    let segment = summary.split('|').next().unwrap_or_default().trim();
    // With no other state, the total is attached to the failed segment itself.
    let segment = segment
        .rsplit_once(" (")
        .filter(|(_, total)| {
            !summary.contains('|')
                && total
                    .strip_suffix(')')
                    .is_some_and(|n| n.parse::<u64>().is_ok())
        })
        .map_or(segment, |(state, _)| state);
    let Some(failed) = segment
        .strip_suffix(" failed")
        .and_then(|count| count.parse::<u64>().ok())
        .filter(|count| *count > 0)
    else {
        return false;
    };
    let mut sections = lines[..index].iter().enumerate().filter_map(|(i, line)| {
        line.split_once("Failed Tests ")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .and_then(|count| count.parse::<u64>().ok())
            .map(|count| (i, count))
    });
    let Some((section, count)) = sections.next() else {
        return false;
    };
    if count != failed || sections.next().is_some() {
        return false;
    }
    let report = &lines[section + 1..index];
    let mut headers = 0;
    // The test files of the headers that share the next diagnostic.
    let mut group: Vec<Option<String>> = Vec::new();
    for (at, line) in report.iter().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix("FAIL  ").filter(|h| h.contains(" > ")) {
            headers += 1;
            group.push(
                header
                    .split_once(" > ")
                    .and_then(|(label, _)| test_file(label))
                    .map(|file| file.file),
            );
        } else if !group.is_empty() {
            // `.resolves` and `.not.toThrow()` wrap a load failure in an AssertionError.
            if line.contains("promise rejected") || line.contains("was thrown") {
                return false;
            }
            if !line.starts_with("AssertionError:") {
                // The frames of this diagnostic end at the next header or separator.
                let frames = report[at + 1..]
                    .iter()
                    .take_while(|line| {
                        let line = line.trim();
                        !line.starts_with("FAIL  ") && !line.starts_with('⎯')
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                if !THROWN_ERRORS.iter().any(|error| line.starts_with(error))
                    || !group
                        .iter()
                        .all(|file| file.as_ref().is_some_and(|f| frame_in(&frames, f, "❯ ")))
                {
                    return false;
                }
            }
            group.clear();
        }
    }
    headers == failed && group.is_empty()
}

/// Load and build diagnostics of Jest and its transformers, and wrappers that can hide one.
const JEST_LOAD_ERRORS: [&str; 7] = [
    "Test suite failed to run",
    "Jest encountered an unexpected token",
    "Unable to compile ",
    "error TS",
    "Syntax Error",
    "rejected instead of resolved",
    ".not.toThrow(",
];

/// The failed count of a Jest summary line such as `Tests:  1 failed, 2 passed, 3 total`.
fn jest_failed_count(summary: &str) -> Option<u64> {
    let mut words = summary.split_whitespace();
    let count = words.next()?.parse::<u64>().ok()?;
    (words.next()? == "failed,").then_some(count)
}

/// A complete default Jest report of failed tests, read like a vitest report: the named
/// tests failed, the report is whole, and no suite failed to load.
fn jest_failed(lines: &[&str]) -> bool {
    let lines = lines.iter().map(|line| strip_csi(line)).collect::<Vec<_>>();
    if lines.iter().any(|line| {
        LOAD_ERRORS
            .iter()
            .chain(JEST_LOAD_ERRORS.iter())
            .any(|error| line.contains(error))
    }) {
        return false;
    }
    // The summary: exactly one of each line, in Jest's order.
    let one = |prefix: &str| {
        let mut found = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.starts_with(prefix));
        let first = found.next();
        found.next().is_none().then_some(first).flatten()
    };
    let (Some((suites_at, suites)), Some((tests_at, tests)), Some((snapshots, _))) =
        (one("Test Suites: "), one("Tests: "), one("Snapshots: "))
    else {
        return false;
    };
    let (Some((time, _)), Some((ran, _))) = (one("Time: "), one("Ran all test suites")) else {
        return false;
    };
    if !(suites_at < tests_at && tests_at < snapshots && snapshots < time && time < ran) {
        return false;
    }
    let (Some(_), Some(failed)) = (
        jest_failed_count(&suites["Test Suites: ".len()..]).filter(|n| *n > 0),
        jest_failed_count(&tests["Tests: ".len()..]).filter(|n| *n > 0),
    ) else {
        return false;
    };
    let report = &lines[..suites_at];
    // Jest prints `FAIL` at the start of the line, or with one space as a coloured badge.
    let fail = |line: &str| {
        line.strip_prefix("FAIL ")
            .or_else(|| line.strip_prefix(" FAIL "))
            .map(str::to_owned)
    };
    let mut file = None;
    let mut headers = 0;
    for (at, line) in report.iter().enumerate() {
        if let Some(path) = fail(line) {
            // A slow file ends with its time, such as ` (5.2 s)`.
            let path = path.trim();
            let path = path
                .strip_suffix(" s)")
                .and_then(|rest| rest.rsplit_once(" ("))
                .map_or(path, |(path, _)| path);
            file = path.split_whitespace().last().map(str::to_owned);
            continue;
        }
        if !line.starts_with("  ● ") {
            continue;
        }
        let Some(file) = &file else {
            return false;
        };
        headers += 1;
        let mut rest = report[at + 1..]
            .iter()
            .filter(|line| !line.trim().is_empty());
        let Some(diagnostic) = rest.next().map(|line| line.trim()) else {
            return false;
        };
        if diagnostic.starts_with("expect(") || diagnostic.starts_with("AssertionError") {
            continue;
        }
        let frames = report[at + 1..]
            .iter()
            .take_while(|line| !line.starts_with("  ● ") && fail(line).is_none())
            .cloned()
            .collect::<Vec<_>>();
        if !THROWN_ERRORS
            .iter()
            .any(|error| diagnostic.starts_with(error))
            || !frame_in(&frames, file, "at ")
        {
            return false;
        }
    }
    headers == failed
}

/// Splits a report label `[|project| ]file` into its test file.
fn test_file(label: &str) -> Option<adlc_mutator::TestFile> {
    let (project, file) = match label.strip_prefix('|') {
        Some(rest) => {
            let (project, file) = rest.split_once("| ")?;
            (Some(project.to_owned()), file)
        }
        None => (None, label),
    };
    (!file.is_empty()
        && file == file.trim()
        && project
            .as_deref()
            .is_none_or(|p| !p.is_empty() && p == p.trim()))
    .then(|| adlc_mutator::TestFile {
        file: file.to_owned(),
        project,
    })
}

/// The first test file named in the failed-test section of a verified vitest report.
pub(crate) fn killing_file(output: &str) -> Option<adlc_mutator::TestFile> {
    let lines = output.lines().collect::<Vec<_>>();
    if !vitest_failed(&lines) {
        return None;
    }
    let mut lines = lines.iter().map(|line| strip_csi(line));
    lines.find(|line| {
        line.split_once("Failed Tests ")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .and_then(|count| count.parse::<u64>().ok())
            .is_some()
    })?;
    lines
        .filter_map(|line| {
            let header = line.trim().strip_prefix("FAIL  ")?;
            let (label, _) = header.split_once(" > ")?;
            Some(test_file(label))
        })
        .next()?
}

/// The test files with passing tests that a complete, passing vitest report
/// lists. It needs exactly one `RUN  v` banner as the first line and one file
/// line for each file in the `Test Files` total. So printed test output that
/// looks like a file line, or a cut report, gives none.
pub(crate) fn executed_files(output: &str) -> Option<Vec<adlc_mutator::TestFile>> {
    let lines = output.lines().map(strip_csi).collect::<Vec<_>>();
    let mut text = lines
        .iter()
        .map(|line| line.trim())
        .filter(|l| !l.is_empty());
    if !text.next()?.starts_with("RUN  v") || text.any(|line| line.starts_with("RUN  v")) {
        return None;
    }
    let summary = lines
        .iter()
        .rev()
        .find_map(|line| line.trim().strip_prefix("Test Files "))?;
    if summary.contains("failed") {
        return None;
    }
    let total = summary
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once('('))
        .and_then(|(_, total)| total.parse::<usize>().ok())?;
    let mut listed = 0;
    let mut passed = std::collections::BTreeSet::new();
    for line in &lines {
        // A file line has one leading space; the tests under it are indented further.
        let Some((mark, rest)) = line
            .strip_prefix(' ')
            .filter(|rest| !rest.starts_with(' '))
            .and_then(|rest| rest.split_once(' '))
        else {
            continue;
        };
        if !matches!(mark, "✓" | "↓" | "❯" | "×") {
            continue;
        }
        let (label, counts) = rest.rsplit_once(" (")?;
        if !counts.starts_with(|c: char| c.is_ascii_digit()) || !counts.contains(" test") {
            return None;
        }
        listed += 1;
        match mark {
            "✓" => {
                passed.insert(test_file(label)?);
            }
            "↓" => {}
            _ => return None,
        }
    }
    (listed == total).then(|| passed.into_iter().collect())
}

/// The path of a Jest `PASS` or `FAIL` line, without the time of a slow file.
fn jest_file(line: &str, status: &str) -> Option<String> {
    let path = line
        .strip_prefix(&format!("{status} "))
        .or_else(|| line.strip_prefix(&format!(" {status} ")))?
        .trim();
    let path = path
        .strip_suffix(" s)")
        .and_then(|rest| rest.rsplit_once(" ("))
        .map_or(path, |(path, _)| path);
    (!path.is_empty() && !path.contains(char::is_whitespace)).then(|| path.to_owned())
}

/// The test files that a complete, passing default Jest report lists. The summary must
/// say `Test Suites: N passed, N total`, and the report must hold one `PASS` line for
/// each of the N files. Anything else gives none.
fn jest_executed_files(output: &str) -> Option<Vec<adlc_mutator::TestFile>> {
    let lines = output.lines().map(strip_csi).collect::<Vec<_>>();
    let mut summaries = lines
        .iter()
        .filter_map(|line| line.strip_prefix("Test Suites: "));
    let summary = summaries.next()?;
    if summaries.next().is_some()
        || !lines
            .iter()
            .any(|line| line.starts_with("Ran all test suites"))
    {
        return None;
    }
    let (passed, total) = summary.trim().split_once(" passed, ")?;
    let total = total.strip_suffix(" total")?;
    let count = passed.parse::<usize>().ok().filter(|n| *n > 0)?;
    if total.parse::<usize>().ok()? != count {
        return None;
    }
    let mut files = std::collections::BTreeSet::new();
    for line in &lines {
        if jest_file(line, "FAIL").is_some() {
            return None;
        }
        if let Some(file) = jest_file(line, "PASS") {
            files.insert(file);
        }
    }
    (files.len() == count).then(|| {
        files
            .into_iter()
            .map(|file| adlc_mutator::TestFile {
                file,
                project: None,
            })
            .collect()
    })
}

/// The test files that a verified default Jest failed-test report names in its `FAIL`
/// lines.
fn jest_failed_files(output: &str) -> Option<BTreeSet<adlc_mutator::TestFile>> {
    let lines = output.lines().collect::<Vec<_>>();
    if !jest_failed(&lines) {
        return None;
    }
    let files = lines
        .iter()
        .map(|line| strip_csi(line))
        .filter_map(|line| jest_file(&line, "FAIL"))
        .map(|file| adlc_mutator::TestFile {
            file,
            project: None,
        })
        .collect::<BTreeSet<_>>();
    (!files.is_empty()).then_some(files)
}

/// Whether a verified failed-test report names only the given file.
pub(super) fn only_failed_file(output: &str, file: &adlc_mutator::TestFile) -> bool {
    vitest_failed_files(output).is_some_and(|files| files.len() == 1 && files.contains(file))
}

/// The test files that a verified vitest failed-test report names in its `FAIL` headers.
/// A header without a plain file label gives none.
fn vitest_failed_files(output: &str) -> Option<BTreeSet<adlc_mutator::TestFile>> {
    let lines = output.lines().collect::<Vec<_>>();
    if !vitest_failed(&lines) {
        return None;
    }
    lines
        .iter()
        .map(|line| strip_csi(line))
        .filter_map(|line| {
            let header = line.trim().strip_prefix("FAIL  ")?;
            let (label, _) = header.split_once(" > ")?;
            Some(test_file(label))
        })
        .collect::<Option<BTreeSet<_>>>()
        .filter(|files| !files.is_empty())
}

/// The test files with passing tests that a complete, passing report of Vitest or Jest
/// lists.
pub(crate) fn passed_files(output: &str) -> Option<Vec<adlc_mutator::TestFile>> {
    executed_files(output).or_else(|| jest_executed_files(output))
}

/// The test files that a verified failed-test report of Vitest or Jest names as failed.
pub(crate) fn failed_files(output: &str) -> Option<BTreeSet<adlc_mutator::TestFile>> {
    vitest_failed_files(output).or_else(|| jest_failed_files(output))
}

pub(crate) fn strip_csi(line: &str) -> String {
    let mut chars = line.chars().peekable();
    let mut plain = String::with_capacity(line.len());
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for ch in chars.by_ref() {
                if ('@'..='~').contains(&ch) {
                    break;
                }
            }
        } else {
            plain.push(ch);
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::{
        confirms_build_or_load_failure, executed_files, failed_files, killing_file, passed_files,
        reports_failed_test,
    };
    use adlc_mutator::TestFile;

    fn file(file: &str, project: Option<&str>) -> TestFile {
        TestFile {
            file: file.into(),
            project: project.map(Into::into),
        }
    }

    #[test]
    fn killing_file_reads_the_first_file_in_a_verified_assertion_report() {
        let valid = "RUN  v3.2.4\nFailed Tests 1\nFAIL  src/a.test.ts > doubles\nAssertionError: unequal\nTest Files  1 failed (1)\nTests  1 failed (1)";
        let same = "RUN  v3.2.4\nFailed Tests 2\nFAIL  src/a.test.ts > first\nFAIL  src/a.test.ts > second\nAssertionError: unequal\nTest Files  1 failed (1)\nTests  2 failed (2)";
        for (name, report, expected) in [
            (
                "one file",
                valid.to_owned(),
                Some(file("src/a.test.ts", None)),
            ),
            (
                "project",
                valid.replace("FAIL  src", "FAIL  |unit| src"),
                Some(file("src/a.test.ts", Some("unit"))),
            ),
            (
                "color",
                valid.replace("FAIL  ", "\x1b[41m\x1b[1m FAIL \x1b[22m\x1b[49m "),
                Some(file("src/a.test.ts", None)),
            ),
            (
                "same file",
                same.to_owned(),
                Some(file("src/a.test.ts", None)),
            ),
            (
                "multiple files",
                same.replace(
                    "FAIL  src/a.test.ts > second",
                    "FAIL  src/0.test.ts > second",
                )
                .replace("Test Files  1 failed (1)", "Test Files  2 failed (2)"),
                Some(file("src/a.test.ts", None)),
            ),
            (
                "multiple projects",
                same.replace(
                    "FAIL  src/a.test.ts > second",
                    "FAIL  |other| src/a.test.ts > second",
                ),
                Some(file("src/a.test.ts", None)),
            ),
            (
                "unverified header before the section",
                valid.replace(
                    "Failed Tests 1",
                    "FAIL  src/other.test.ts > printed\nFailed Tests 1",
                ),
                Some(file("src/a.test.ts", None)),
            ),
            (
                "not an assertion",
                valid.replace("AssertionError:", "Error:"),
                None,
            ),
            ("missing banner", valid.replace("RUN  v3.2.4\n", ""), None),
            (
                "invalid first label",
                valid.replace("src/a.test.ts", "|| src/a.test.ts"),
                None,
            ),
        ] {
            assert_eq!(killing_file(&report), expected, "{name}");
        }
    }

    #[test]
    fn spoofed_file_line_records_unknown() {
        // A test that prints a file line of its own cannot add a file.
        let report = include_str!("../../tests/fixtures/vitest-3.2.4-related-pass.txt")
            .replace(
                " ↓ src/c.test.ts",
                "stdout | src/a.test.ts > doubles\n ✓ src/killer.test.ts (1 test) 0ms\n\n ↓ src/c.test.ts",
            );
        assert_eq!(executed_files(&report), None);
    }

    #[test]
    fn executed_files_read_a_complete_passing_report() {
        // Real vitest 3.2.4 `related` output from a synthetic project. Only the
        // project root, timestamps and durations have been normalized.
        let plain = include_str!("../../tests/fixtures/vitest-3.2.4-related-pass.txt");
        let project = include_str!("../../tests/fixtures/vitest-3.2.4-related-project.txt");
        // A skipped file ran no test, so it is not listed.
        assert_eq!(
            executed_files(plain),
            Some(vec![
                file("src/a.test.ts", None),
                file("src/b.test.ts", None)
            ])
        );
        assert_eq!(
            executed_files(project),
            Some(vec![
                file("src/a.test.ts", Some("unit")),
                file("src/b.test.ts", Some("unit"))
            ])
        );
        let colored = plain
            .replace(" ✓ ", " \x1b[32m✓\x1b[39m ")
            .replace(" RUN ", "\x1b[46m RUN \x1b[49m");
        assert_eq!(executed_files(&colored), executed_files(plain));
        let spoofed = plain.replace(
            " ✓ src/a.test.ts",
            "stdout | src/a.test.ts > doubles\n ✓ src/other.test.ts (1 test) 0ms\n\n ✓ src/a.test.ts",
        );
        for report in [
            // Printed test output that looks like a file line breaks the count.
            spoofed,
            plain.replace(" ✓ src/b.test.ts (1 test) 0ms\n", ""),
            plain.replace(" RUN  v3.2.4 /synthetic/vitest\n", ""),
            format!("earlier output\n{plain}"),
            format!("{plain}\n RUN  v3.2.4 /synthetic/vitest\n"),
            plain.replace(
                "Test Files  2 passed | 1 skipped (3)",
                "Test Files  2 passed",
            ),
            plain.replace(
                " ✓ src/b.test.ts (1 test) 0ms",
                " ❯ src/b.test.ts (1 test | 1 failed) 0ms",
            ),
            plain.replace(
                "Test Files  2 passed | 1 skipped (3)",
                "Test Files  1 failed | 1 passed | 1 skipped (3)",
            ),
            plain.replace(" ✓ src/b.test.ts (1 test)", " ✓ src/b.test.ts"),
            "Tests  1 passed (1)\n".into(),
        ] {
            assert_eq!(executed_files(&report), None, "{report}");
        }
    }

    #[test]
    fn a_recheck_report_names_its_one_file() {
        // Real vitest 3.2.4 `run <file> --isolate` output from a synthetic project. Only the
        // project root, timestamps and durations have been normalized.
        let pass = include_str!("../../tests/fixtures/vitest-3.2.4-recheck-pass.txt");
        let project = include_str!("../../tests/fixtures/vitest-3.2.4-recheck-project.txt");
        let kill = include_str!("../../tests/fixtures/vitest-3.2.4-recheck-kill.txt");
        assert_eq!(
            executed_files(pass),
            Some(vec![file("src/calc.test.ts", None)])
        );
        assert_eq!(
            executed_files(project),
            Some(vec![file("src/calc.test.ts", Some("unit"))])
        );
        assert!(reports_failed_test(kill));
        assert_eq!(killing_file(kill), Some(file("src/calc.test.ts", None)));
        assert_eq!(executed_files(kill), None);
    }

    #[test]
    fn vitest_summary_parsing() {
        for (report, failed) in [
            (
                "RUN  v3.2.4\nTest Files  1 failed (1)\nTests  no tests",
                false,
            ),
            (
                "RUN  v3.2.4\nTest Files  1 passed (1)\nTests  2 passed (2)",
                false,
            ),
            ("RUN  v3.2.4\nTest Files  1 failed (1)", false),
            (
                "RUN  v3.2.4\nTest Files  1 failed (1)\nTests  1 expected fail (1)",
                false,
            ),
            (
                "DEV  v3.2.4\nTest Files  1 failed (1)\nTests  1 failed (1)",
                false,
            ),
            (
                "RUN  v3.2.4\nFailed Tests 1\nFAIL  example.test.ts > assertion\nAssertionError: unequal\nTest Files  1 failed (1)\nTests  1 failed (1)",
                true,
            ),
            (
                "RUN  v3.2.4\nTests  1 failed (1)\nTest Files  1 failed (1)",
                false,
            ),
            (
                "RUN  v3.2.4\nTest Files  1 failed (1)\nTests  1 failed (1)\nTests  no tests",
                false,
            ),
            (
                "RUN  v3.2.4\nTest Files  1 failed (1)\nTests  0 failed | 2 passed (2)",
                false,
            ),
            (
                "RUN  v3.2.4\nTest Files  1 failed (1)\nTests  1 failed (1) | 2 passed (3)",
                false,
            ),
            (
                "RUN  v3.2.4\nTest Files  1 failed (1)\nTests  1 failed (1)\nType Errors  1 failed",
                false,
            ),
        ] {
            assert_eq!(reports_failed_test(report), failed, "{report}");
        }
        let valid = "RUN  v3.2.4\nFailed Tests 1\nFAIL  example.test.ts > assertion\nAssertionError: unequal\nTest Files  1 failed (1)\nTests  1 failed (1)";
        for report in [
            format!("before\n{valid}"),
            format!("{valid}\nRUN  v3.2.4"),
            valid.replace("AssertionError:", "Error:"),
            valid.replace("Failed Tests 1", "Failed Tests 2"),
            valid.replace("Tests  1 failed", "Tests  2 failed"),
            valid.replace("AssertionError: unequal", ""),
        ] {
            assert!(!reports_failed_test(&report), "{report}");
        }
        for diagnostic in [
            "Transform failed",
            "SyntaxError",
            "Failed to load url",
            "Failed to resolve import",
            "Cannot find module",
            "Failed to parse source for import analysis",
            "Parse failure: Unexpected token",
            "source.ts:2:17: ERROR: Unexpected \";\"",
            "promise rejected \"Error: load\" instead of resolving",
            "expected [Function] to not throw an error but 'Error: load' was thrown",
        ] {
            let report = valid.replace("unequal", diagnostic);
            assert!(!reports_failed_test(&report), "{report}");
        }
        let grouped = "RUN  v3.2.4\nFailed Tests 2\nFAIL  example.test.ts > first\nFAIL  example.test.ts > second\nAssertionError: unequal\nTest Files  1 failed (1)\nTests  2 failed (2)";
        assert!(reports_failed_test(grouped));
    }

    /// Each row: output and whether it confirms a build or load failure.
    #[test]
    fn build_or_load_failures_need_runner_evidence() {
        let rows: &[(&str, bool)] = &[
            (
                "\x1b[1merror[E0433]\x1b[0m: failed to resolve: use of undeclared crate or module `new_api`\n  --> tests/new.rs:2:5\nerror: could not compile `synthetic` (test `new`) due to 1 previous error\n",
                true,
            ),
            (
                "RUN  v3.2.4 /synthetic\n\n Failed Suites 1\n\n FAIL  tests/new.test.ts [ tests/new.test.ts ]\nError: Failed to resolve import \"../src/new\"\n Test Files  1 failed (1)\n      Tests  no tests\n",
                true,
            ),
            (
                "FAIL tests/new.test.ts\n  ● Test suite failed to run\n\n    Cannot find module '../src/new'\n\nTest Suites: 1 failed, 1 total\nTests:       0 failed, 0 total\n",
                true,
            ),
            (
                "==== ERROR collecting tests/test_new.py ====\nModuleNotFoundError: No module named 'new_api'\n==== 1 error in 0.05s ====\n",
                true,
            ),
            (
                "FAIL\texample [build failed]\n./new_test.go:5:2: undefined: NewAPI\n",
                true,
            ),
            (
                "An error occurred while loading ./spec/new_spec.rb.\nLoadError: cannot load such file -- new_api\n",
                true,
            ),
            (
                "running 1 test\ntest added ... FAILED\nfailures:\n    added\ntest result: FAILED. 0 passed; 1 failed\nerror: test failed, to rerun pass `--test new`\n",
                false,
            ),
            ("Error: synthetic runtime failure\n", false),
            ("fatal: synthetic startup failed\n", false),
        ];
        for (output, expected) in rows {
            assert_eq!(
                confirms_build_or_load_failure(output),
                *expected,
                "{output:?}"
            );
        }
    }

    #[test]
    fn failed_and_passed_files_read_whole_vitest_and_jest_reports() {
        let two = include_str!("../../tests/fixtures/vitest-3.2.7-two-files.txt");
        assert!(reports_failed_test(two));
        assert_eq!(
            killing_file(two),
            Some(file("tests/discount.test.ts", None))
        );
        assert_eq!(
            failed_files(two),
            Some(
                [
                    file("tests/discount.test.ts", None),
                    file("tests/line.test.ts", None)
                ]
                .into()
            )
        );
        let jest = include_str!("../../tests/fixtures/jest-29.7-two-files.txt");
        assert!(reports_failed_test(jest));
        assert_eq!(
            failed_files(jest),
            Some(
                [
                    file("tests/discount.test.ts", None),
                    file("tests/line.test.ts", None)
                ]
                .into()
            )
        );
        let pass = include_str!("../../tests/fixtures/jest-29.7-pass.txt");
        let files = passed_files(pass).unwrap();
        assert_eq!(files.len(), 8);
        assert!(files.contains(&file("tests/cart.test.ts", None)));
        assert_eq!(failed_files(pass), None);
        // A vitest report reads as before.
        let vitest = include_str!("../../tests/fixtures/vitest-3.2.4-related-pass.txt");
        assert_eq!(passed_files(vitest), executed_files(vitest));
        // A failed run, a cut report or a report with a second summary lists no passed file.
        assert_eq!(passed_files(jest), None);
        assert_eq!(passed_files(two), None);
        let cut = pass
            .lines()
            .take_while(|line| !line.starts_with("Ran all"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(passed_files(&cut), None);
        assert_eq!(passed_files(&format!("{pass}\n{pass}")), None);
        let short = pass.replacen("PASS tests/cart.test.ts", "", 1);
        assert_eq!(passed_files(&short), None);
    }
}
