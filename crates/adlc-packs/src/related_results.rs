//! Counts from a known runner's human-readable final summary.
//!
//! Output is untrusted: a test or another program can print a summary. These counts do not
//! establish test identities, prove a frozen test ran, or decide whether a command passed.

/// The runner that the caller has independently identified for one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    CargoTest,
    CargoNextest,
    Vitest,
    Jest,
    NodeTest,
    Rspec,
    Minitest,
    Playwright,
    Other,
}

/// The number of tests reported as executed, excluding skips and other unrun tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    KnownZero,
    KnownPositive(usize),
    Unknown,
}

/// Classify one command's complete output. `complete` must be false for a cut, missing,
/// unreadable, timed-out or otherwise incomplete capture. The caller must identify the
/// runner from the command, not from output, and must pass both output streams together.
/// A known zero is only a warning. Neither a positive count nor unknown proves any test ran.
pub fn classify(runner: Runner, output: &str, complete: bool) -> Count {
    if !complete || !output.ends_with('\n') {
        return Count::Unknown;
    }
    let Some(output) = without_color(output) else {
        return Count::Unknown;
    };
    let lines: Vec<&str> = output.lines().map(str::trim).collect();
    let count = match runner {
        Runner::CargoTest => cargo(&lines),
        Runner::CargoNextest => nextest(&lines),
        Runner::Vitest => vitest(&lines),
        Runner::Jest => jest(&lines),
        Runner::NodeTest => node(&lines),
        Runner::Rspec => ruby(&lines, false),
        Runner::Minitest => ruby(&lines, true),
        Runner::Playwright => playwright(&lines),
        Runner::Other => None,
    };
    match count {
        Some(0) => Count::KnownZero,
        Some(n) => Count::KnownPositive(n),
        None => Count::Unknown,
    }
}

// Only SGR colour sequences are removed. Other control sequences can change what a line says.
fn without_color(text: &str) -> Option<String> {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next()? != '[' {
                return None;
            }
            loop {
                match chars.next()? {
                    'm' => break,
                    c if c.is_ascii_digit() || c == ';' => {}
                    _ => return None,
                }
            }
        } else if c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
            return None;
        } else {
            result.push(c);
        }
    }
    // Bare carriage returns can overwrite an earlier line in terminal output.
    if result.replace("\r\n", "").contains('\r') {
        return None;
    }
    Some(result)
}

fn number(text: &str) -> Option<usize> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn pair(text: &str) -> Option<(usize, &str)> {
    let (n, label) = text.trim().split_once(' ')?;
    Some((number(n)?, label.trim()))
}

// Require precisely one line with the prefix, even if a duplicate is malformed.
fn unique<'a>(lines: &'a [&str], prefix: &str) -> Option<(usize, &'a str)> {
    let mut found = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| line.strip_prefix(prefix).map(|rest| (i, rest)));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

// Read distinct `N label` parts, rejecting unrecognized or repeated labels.
fn parts(text: &str, separator: &str, labels: &[&str]) -> Option<Vec<Option<usize>>> {
    let mut counts = vec![None; labels.len()];
    for part in text.split(separator) {
        let (n, label) = pair(part)?;
        let index = labels.iter().position(|expected| *expected == label)?;
        if counts[index].replace(n).is_some() {
            return None;
        }
    }
    Some(counts)
}

fn cargo(lines: &[&str]) -> Option<usize> {
    let mut open = None;
    let mut seen = false;
    let mut total = 0usize;
    for line in lines {
        if let Some(rest) = line.strip_prefix("running ") {
            let (n, label) = pair(rest)?;
            if !matches!(label, "test" | "tests") || open.replace(n).is_some() {
                return None;
            }
        } else if let Some(rest) = line.strip_prefix("test result: ") {
            let announced = open.take()?;
            let (status, rest) = rest.split_once(". ")?;
            if !matches!(status, "ok" | "FAILED") {
                return None;
            }
            let fields: Vec<_> = rest.split("; ").collect();
            if fields.len() != 6 || !fields[5].starts_with("finished in ") {
                return None;
            }
            let counts = parts(
                &fields[..5].join("; "),
                "; ",
                &["passed", "failed", "ignored", "measured", "filtered out"],
            )?;
            let passed = counts[0]?;
            let failed = counts[1]?;
            let ignored = counts[2]?;
            let measured = counts[3]?;
            counts[4]?;
            if (status == "ok" && failed != 0) || (status == "FAILED" && failed == 0) {
                return None;
            }
            if passed
                .checked_add(failed)?
                .checked_add(ignored)?
                .checked_add(measured)?
                != announced
            {
                return None;
            }
            total = total.checked_add(passed)?.checked_add(failed)?;
            seen = true;
        }
    }
    (seen && open.is_none()).then_some(total)
}

fn nextest(lines: &[&str]) -> Option<usize> {
    let (_, rest) = unique(lines, "Summary [")?;
    let (_, rest) = rest.split_once("] ")?;
    let (run, detail) = rest
        .split_once(" tests run: ")
        .or_else(|| rest.split_once(" test run: "))?;
    let run = number(run)?;
    let counts = parts(detail, ", ", &["passed", "failed", "skipped"])?;
    let passed = counts[0]?;
    let failed = counts[1].unwrap_or(0);
    counts[2]?;
    (passed.checked_add(failed)? == run).then_some(run)
}

// Vitest writes a breakdown followed by its total in parentheses.
fn vitest_counts(summary: &str, labels: &[&str]) -> Option<Vec<Option<usize>>> {
    let (detail, total) = summary.rsplit_once(" (")?;
    let total = number(total.strip_suffix(')')?)?;
    let counts = parts(detail, " | ", labels)?;
    let sum = counts
        .iter()
        .flatten()
        .try_fold(0usize, |sum, n| sum.checked_add(*n))?;
    (sum == total).then_some(counts)
}

fn vitest(lines: &[&str]) -> Option<usize> {
    let (banner, _) = unique(lines, "RUN  v")?;
    let no_files: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("No test files found, exiting with code "))
        .collect();
    let summary_count = lines
        .iter()
        .filter(|line| line.starts_with("Tests  "))
        .count();
    if !no_files.is_empty() {
        return (no_files.len() == 1
            && no_files[0].0 > banner
            && summary_count == 0
            && matches!(
                *no_files[0].1,
                "No test files found, exiting with code 0"
                    | "No test files found, exiting with code 1"
            )
            && !lines.iter().any(|line| line.starts_with("Test Files  ")))
        .then_some(0);
    }
    let (files, file_summary) = unique(lines, "Test Files  ")?;
    let (tests, summary) = unique(lines, "Tests  ")?;
    let (duration, _) = unique(lines, "Duration  ")?;
    if !(banner < files && files < tests && tests < duration) {
        return None;
    }
    let files = vitest_counts(file_summary, &["passed", "failed", "skipped"])?;
    if summary == "no tests" {
        return (files[0].unwrap_or(0) == 0).then_some(0);
    }
    let counts = vitest_counts(summary, &["passed", "failed", "skipped", "todo"])?;
    counts[0].unwrap_or(0).checked_add(counts[1].unwrap_or(0))
}

fn jest(lines: &[&str]) -> Option<usize> {
    // Jest's no-match report has no normal summary; its explicit `0 matches` distinguishes it
    // from a similarly worded error printed by an unrelated tool.
    let no_tests: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("No tests found, exiting with code "))
        .collect();
    if !no_tests.is_empty() {
        return (no_tests.len() == 1
            && matches!(
                *no_tests[0].1,
                "No tests found, exiting with code 0" | "No tests found, exiting with code 1"
            )
            && lines
                .iter()
                .any(|line| *line == "0 matches" || line.ends_with(" - 0 matches"))
            && !lines
                .iter()
                .any(|line| line.starts_with("Tests:") || line.starts_with("Test Suites:")))
        .then_some(0);
    }
    let (suites, suite_summary) = unique(lines, "Test Suites:")?;
    let (tests, detail) = unique(lines, "Tests:")?;
    let (snapshots, snapshot_value) = unique(lines, "Snapshots:")?;
    let (time, time_value) = unique(lines, "Time:")?;
    let (end, end_value) = unique(lines, "Ran all test suites")?;
    if !(suites < tests && tests < snapshots && snapshots < time && time < end)
        || snapshot_value.trim().is_empty()
        || time_value.trim().is_empty()
        || !end_value.ends_with('.')
    {
        return None;
    }
    let suite_counts = parts(
        suite_summary.trim(),
        ", ",
        &["passed", "failed", "skipped", "total"],
    )?;
    let suite_sum = suite_counts[..3]
        .iter()
        .flatten()
        .try_fold(0usize, |sum, n| sum.checked_add(*n))?;
    if suite_sum != suite_counts[3]? {
        return None;
    }
    let counts = parts(
        detail.trim(),
        ", ",
        &["passed", "failed", "skipped", "todo", "total"],
    )?;
    let total = counts[4]?;
    let sum = counts[..4]
        .iter()
        .flatten()
        .try_fold(0usize, |sum, n| sum.checked_add(*n))?;
    if sum != total {
        return None;
    }
    counts[0].unwrap_or(0).checked_add(counts[1].unwrap_or(0))
}

fn node(lines: &[&str]) -> Option<usize> {
    // The TAP and spec reporters use the same final fields with different prefixes.
    let normalized: Vec<&str> = lines
        .iter()
        .map(|line| {
            line.strip_prefix("# ")
                .or_else(|| line.strip_prefix("ℹ "))
                .unwrap_or("")
        })
        .collect();
    let get = |key: &str| -> Option<(usize, usize)> {
        let (at, value) = unique(&normalized, key)?;
        Some((at, number(value)?))
    };
    let (at, tests) = get("tests ")?;
    let (pass_at, passed) = get("pass ")?;
    let (fail_at, failed) = get("fail ")?;
    let (cancel_at, cancelled) = get("cancelled ")?;
    let (skip_at, skipped) = get("skipped ")?;
    let (todo_at, todo) = get("todo ")?;
    let (duration, value) = unique(&normalized, "duration_ms ")?;
    if !(at < pass_at
        && pass_at < fail_at
        && fail_at < cancel_at
        && cancel_at < skip_at
        && skip_at < todo_at
        && todo_at < duration)
        || value
            .parse::<f64>()
            .ok()
            .is_none_or(|n| !n.is_finite() || n < 0.0)
        || cancelled != 0
    {
        return None;
    }
    let ran = passed.checked_add(failed)?;
    (ran.checked_add(skipped)?.checked_add(todo)? == tests).then_some(ran)
}

fn ruby(lines: &[&str], minitest: bool) -> Option<usize> {
    let (finished, _) = unique(lines, "Finished in ")?;
    let marker = if minitest { " runs, " } else { " example" };
    let summaries: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            line.contains(marker) && line.chars().next().is_some_and(|c| c.is_ascii_digit())
        })
        .collect();
    if summaries.len() != 1 || summaries[0].0 <= finished {
        return None;
    }
    let labels: &[&str] = if minitest {
        &["runs", "assertions", "failures", "errors", "skips"]
    } else {
        &["examples", "failures", "pending"]
    };
    let mut counts = vec![None; labels.len()];
    for part in summaries[0].1.split(", ") {
        let (n, label) = pair(part)?;
        let label = match label {
            "example" if n == 1 => "examples",
            "failure" if n == 1 => "failures",
            other => other,
        };
        let index = labels.iter().position(|expected| *expected == label)?;
        if counts[index].replace(n).is_some() {
            return None;
        }
    }
    let tests = counts[0]?;
    if minitest {
        counts[1]?;
        let failures = counts[2]?;
        let errors = counts[3]?;
        let skipped = counts[4]?;
        if failures.checked_add(errors)?.checked_add(skipped)? > tests {
            return None;
        }
        tests.checked_sub(skipped)
    } else {
        let failed = counts[1]?;
        let pending = counts[2].unwrap_or(0);
        if failed.checked_add(pending)? > tests {
            return None;
        }
        tests.checked_sub(pending)
    }
}

fn playwright(lines: &[&str]) -> Option<usize> {
    let no_tests: Vec<_> = lines
        .iter()
        .filter(|line| matches!(**line, "Error: No tests found" | "Error: No tests found."))
        .collect();
    if !no_tests.is_empty() {
        let has_summary = lines.iter().any(|line| {
            line.split_once(' ').is_some_and(|(first, rest)| {
                number(first).is_some()
                    && ["passed", "failed", "flaky", "skipped", "did not run"]
                        .iter()
                        .any(|label| rest == *label || rest.starts_with(&format!("{label} (")))
            })
        });
        return (no_tests.len() == 1
            && !has_summary
            && !lines.iter().any(|line| line.starts_with("Running ")))
        .then_some(0);
    }
    let (start, header) = unique(lines, "Running ")?;
    let (tests, rest) = header.split_once(' ')?;
    let tests = number(tests)?;
    if !(rest.starts_with("test using ") || rest.starts_with("tests using ")) {
        return None;
    }
    let labels = ["passed", "failed", "flaky", "skipped", "did not run"];
    let mut counts = [None; 5];
    for (at, line) in lines.iter().enumerate() {
        let Some((first, rest)) = line.split_once(' ') else {
            continue;
        };
        let Some(n) = number(first) else { continue };
        let label = rest.split(" (").next().unwrap_or(rest);
        if at < start && labels.contains(&label) {
            return None;
        }
        if at <= start {
            continue;
        }
        let index = labels.iter().position(|expected| *expected == label)?;
        if rest != label && (!rest.ends_with(')') || !rest.starts_with(&format!("{label} ("))) {
            return None;
        }
        if counts[index].replace(n).is_some() {
            return None;
        }
    }
    let sum = counts
        .iter()
        .flatten()
        .try_fold(0usize, |sum, n| sum.checked_add(*n))?;
    let ran = counts[0]
        .unwrap_or(0)
        .checked_add(counts[1].unwrap_or(0))?
        .checked_add(counts[2].unwrap_or(0))?;
    (counts.iter().any(Option::is_some) && sum == tests).then_some(ran)
}

#[cfg(test)]
mod tests {
    use super::{Count::*, Runner::*, classify};

    #[test]
    fn related_results_classify_only_complete_consistent_summaries() {
        let cases = [
            (
                "cargo zero",
                CargoTest,
                "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in 0.00s\n",
                true,
                KnownZero,
            ),
            (
                "cargo targets",
                CargoTest,
                "running 2 tests\ntest result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s\nrunning 1 test\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n",
                true,
                KnownPositive(2),
            ),
            (
                "cargo mismatch",
                CargoTest,
                "running 1 test\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
                true,
                Unknown,
            ),
            (
                "cargo contradictory status",
                CargoTest,
                "running 1 test\ntest result: ok. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
                true,
                Unknown,
            ),
            (
                "cargo unfinished target",
                CargoTest,
                "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\nrunning 1 test\n",
                true,
                Unknown,
            ),
            (
                "nextest",
                CargoNextest,
                "Summary [   0.010s] 2 tests run: 1 passed, 1 failed, 3 skipped\n",
                true,
                KnownPositive(2),
            ),
            (
                "nextest zero",
                CargoNextest,
                "Summary [   0.010s] 0 tests run: 0 passed, 4 skipped\n",
                true,
                KnownZero,
            ),
            (
                "nextest mismatch",
                CargoNextest,
                "Summary [0s] 2 tests run: 1 passed, 0 skipped\n",
                true,
                Unknown,
            ),
            (
                "vitest",
                Vitest,
                " RUN  v3.2.4 /app\n Test Files  1 passed (1)\n Tests  2 passed | 1 skipped (3)\n Duration  20ms\n",
                true,
                KnownPositive(2),
            ),
            (
                "vitest no tests",
                Vitest,
                " RUN  v3.2.4 /app\n No test files found, exiting with code 1\n",
                true,
                KnownZero,
            ),
            (
                "vitest skipped",
                Vitest,
                " RUN  v3.2.4 /app\n Test Files  1 skipped (1)\n Tests  3 skipped (3)\n Duration  20ms\n",
                true,
                KnownZero,
            ),
            (
                "vitest mismatch",
                Vitest,
                " RUN  v3.2.4 /app\n Test Files  1 passed (1)\n Tests  2 passed (3)\n Duration  20ms\n",
                true,
                Unknown,
            ),
            (
                "vitest contradictory no tests",
                Vitest,
                " RUN  v3.2.4 /app\n No test files found, exiting with code 1\n Test Files  1 passed (1)\n Tests  1 passed (1)\n Duration  20ms\n",
                true,
                Unknown,
            ),
            (
                "jest",
                Jest,
                "Test Suites: 1 passed, 1 total\nTests: 1 passed, 1 skipped, 2 total\nSnapshots: 0 total\nTime: 0 s\nRan all test suites.\n",
                true,
                KnownPositive(1),
            ),
            (
                "jest no tests",
                Jest,
                "No tests found, exiting with code 1\n0 matches\n",
                true,
                KnownZero,
            ),
            (
                "jest incomplete",
                Jest,
                "Test Suites: 1 passed, 1 total\nTests: 1 passed, 1 total\nSnapshots: 0 total\nTime: 0 s\n",
                true,
                Unknown,
            ),
            (
                "jest contradictory suites",
                Jest,
                "Test Suites: 1 passed, 2 total\nTests: 1 passed, 1 total\nSnapshots: 0 total\nTime: 0 s\nRan all test suites.\n",
                true,
                Unknown,
            ),
            (
                "node tap",
                NodeTest,
                "# tests 3\n# pass 1\n# fail 1\n# cancelled 0\n# skipped 1\n# todo 0\n# duration_ms 10.2\n",
                true,
                KnownPositive(2),
            ),
            (
                "node spec zero",
                NodeTest,
                "ℹ tests 1\nℹ pass 0\nℹ fail 0\nℹ cancelled 0\nℹ skipped 1\nℹ todo 0\nℹ duration_ms 10\n",
                true,
                KnownZero,
            ),
            (
                "node cancelled",
                NodeTest,
                "# tests 1\n# pass 0\n# fail 0\n# cancelled 1\n# skipped 0\n# todo 0\n# duration_ms 10\n",
                true,
                Unknown,
            ),
            (
                "rspec",
                Rspec,
                "Finished in 0.1 seconds\n3 examples, 1 failure, 1 pending\n",
                true,
                KnownPositive(2),
            ),
            (
                "rspec pending",
                Rspec,
                "Finished in 0.1 seconds\n1 example, 0 failures, 1 pending\n",
                true,
                KnownZero,
            ),
            (
                "minitest",
                Minitest,
                "Finished in 0.1s, 10 runs/s\n2 runs, 1 assertions, 0 failures, 0 errors, 1 skips\n",
                true,
                KnownPositive(1),
            ),
            (
                "minitest mismatch",
                Minitest,
                "Finished in 0.1s\n1 runs, 0 assertions, 1 failures, 1 errors, 0 skips\n",
                true,
                Unknown,
            ),
            (
                "playwright",
                Playwright,
                "Running 3 tests using 1 worker\n  1 skipped\n  2 passed (1s)\n",
                true,
                KnownPositive(2),
            ),
            (
                "playwright skipped",
                Playwright,
                "Running 2 tests using 1 worker\n  2 skipped\n",
                true,
                KnownZero,
            ),
            (
                "playwright no tests",
                Playwright,
                "Error: No tests found.\n",
                true,
                KnownZero,
            ),
            (
                "playwright contradictory no tests",
                Playwright,
                "Error: No tests found.\n1 passed (1s)\n",
                true,
                Unknown,
            ),
            (
                "playwright interrupted",
                Playwright,
                "Running 2 tests using 1 worker\n1 passed (1s)\n1 interrupted\n",
                true,
                Unknown,
            ),
            (
                "playwright incomplete",
                Playwright,
                "Running 3 tests using 1 worker\n  2 passed (1s)\n",
                true,
                Unknown,
            ),
            (
                "unknown runner",
                Other,
                "Error: No tests found.\n",
                true,
                Unknown,
            ),
            (
                "wrong runner",
                NodeTest,
                "Error: No tests found.\n",
                true,
                Unknown,
            ),
            (
                "cut capture",
                CargoNextest,
                "Summary [0s] 0 tests run: 0 passed, 0 skipped\n",
                false,
                Unknown,
            ),
            (
                "cut line",
                CargoNextest,
                "Summary [0s] 0 tests run: 0 passed, 0 skipped",
                true,
                Unknown,
            ),
            (
                "duplicate summary",
                CargoNextest,
                "Summary [0s] 0 tests run: 0 passed, 0 skipped\nSummary [0s] 1 tests run: 1 passed, 0 skipped\n",
                true,
                Unknown,
            ),
            (
                "colour",
                CargoNextest,
                "\u{1b}[32mSummary\u{1b}[0m [0s] 1 tests run: 1 passed, 0 skipped\n",
                true,
                KnownPositive(1),
            ),
            (
                "terminal overwrite",
                CargoNextest,
                "\u{1b}[2KSummary [0s] 0 tests run: 0 passed, 0 skipped\n",
                true,
                Unknown,
            ),
        ];
        for (name, runner, output, complete, expected) in cases {
            assert_eq!(classify(runner, output, complete), expected, "{name}");
        }
    }
}
