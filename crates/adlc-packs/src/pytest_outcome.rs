//! What a failed pytest run proves at `test-first` (contract §6, "`test-first`: pytest
//! outcomes").
//!
//! pytest ends a failed run with a short summary: one `FAILED <node id> - <message>` line for
//! each test that failed, and one `ERROR <node id> - <message>` line for each collection,
//! import or setup error. Its exit code says more: `1` when tests ran and some failed or
//! errored, `2` when it stopped, such as after a collection error, `3` for an internal error,
//! `4` for a usage error and `5` when it collected no test.
//!
//! Only a failed test of the run is proof that behaviour is missing. A collection, import
//! or setup error, an expected failure that passed (`XPASS(strict)`), a test that ran until
//! the time limit of pytest-timeout and a run with no test prove nothing.
use crate::PackError;

/// The most entries that a refusal names.
const SHOWN: usize = 20;

/// The format name of the pytest summary in a runner form (`failureSummary`).
pub(crate) const PYTEST: &str = "pytest";

/// One line of the short test summary.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    /// `FAILED` or `ERROR`.
    failed: bool,
    /// The node id, such as `tests/test_a.py::test_adds[2]`.
    node: String,
    /// The text after ` - `, or empty.
    message: String,
}

impl Entry {
    /// The path of the test file in the node id, with `/` and without a leading `./`.
    fn path(&self) -> String {
        let path = self.node.split("::").next().unwrap_or(&self.node);
        let mut path = path.replace('\\', "/");
        while let Some(rest) = path.strip_prefix("./") {
            path = rest.to_string();
        }
        path
    }

    /// Whether the node id names a test file of the run. pytest names the file from its
    /// root folder. That folder can be a member folder below the repository top, so a run
    /// file that ends with the path counts too.
    fn in_run(&self, run_files: &[String]) -> bool {
        let path = self.path();
        !path.is_empty()
            && run_files
                .iter()
                .any(|file| *file == path || file.ends_with(&format!("/{path}")))
    }

    /// Whether the test ran until the time limit of pytest-timeout.
    fn timed_out(&self) -> bool {
        self.message.starts_with("Failed: Timeout")
    }

    /// Whether the test is an expected failure that passed.
    fn passed_unexpectedly(&self) -> bool {
        self.message.starts_with("[XPASS(strict)]")
    }

    fn shown(&self) -> String {
        let known = adlc_evidence::known_from_env();
        let known: Vec<_> = known.iter().map(String::as_str).collect();
        let text = if self.message.is_empty() {
            self.node.clone()
        } else {
            format!("{} - {}", self.node, self.message)
        };
        let text: String = adlc_evidence::scrub(&text, &known)
            .chars()
            .filter(|c| !c.is_control() && *c != '`')
            .take(200)
            .collect();
        format!("`{text}`")
    }
}

/// The lines of the short test summary, in output order.
fn entries(output: &str) -> Vec<Entry> {
    let mut found = Vec::new();
    for line in output.lines() {
        let line = crate::mutation::test_report::strip_csi(line);
        let line = line.trim_end();
        let (failed, rest) = if let Some(rest) = line.strip_prefix("FAILED ") {
            (true, rest)
        } else if let Some(rest) = line.strip_prefix("ERROR ") {
            (false, rest)
        } else {
            continue;
        };
        let (node, message) = rest.split_once(" - ").unwrap_or((rest, ""));
        let node = node.trim();
        if node.is_empty() {
            continue;
        }
        let entry = Entry {
            failed,
            node: node.to_string(),
            message: message.trim().to_string(),
        };
        if !found.contains(&entry) {
            found.push(entry);
        }
    }
    found
}

fn listed(entries: &[&Entry]) -> String {
    let mut shown: Vec<String> = entries.iter().take(SHOWN).map(|e| e.shown()).collect();
    if entries.len() > SHOWN {
        shown.push(format!("and {} more", entries.len() - SHOWN));
    }
    shown.join(", ")
}

/// The `test-first` refusal for a failed pytest run, or `None` when the output is proof.
/// `exit` is the exit code of the command, and `run_files` are the run's changed test files.
///
/// 1. Exit code 5: pytest collected or selected no test. Refuse.
/// 2. A failed test of a run file that did not time out and is not an expected failure that
///    passed: proof.
/// 3. A failed test of a run file that timed out: refuse with `test-timed-out`.
/// 4. A collection, import or setup error: refuse.
/// 5. Only failed tests outside the run files: refuse with `test-failed-outside-run`.
/// 6. Only expected failures of the run that passed: refuse.
/// 7. No summary line: refuse, because the core cannot tell what failed.
pub(crate) fn refusal(
    output: &str,
    exit: i32,
    label: &str,
    run_files: &[String],
) -> Option<PackError> {
    if exit == 5 {
        return Some(
            PackError::new(
                format!(
                    "{label} failed because pytest collected no test (exit code 5). A run with no test proves nothing."
                ),
                "Make sure that pytest collects the run's tests: name each test file `test_*.py` or `*_test.py`, and each test function `test_*`. Do not deselect or skip them. Commit only the test files, then call done.",
            )
            .with_cause("test-failed"),
        );
    }
    let found = entries(output);
    let failures: Vec<&Entry> = found.iter().filter(|e| e.failed).collect();
    let own: Vec<&Entry> = failures
        .iter()
        .copied()
        .filter(|e| e.in_run(run_files))
        .collect();
    if own
        .iter()
        .any(|e| !e.timed_out() && !e.passed_unexpectedly())
    {
        return None;
    }
    let timed_out: Vec<&Entry> = own.iter().copied().filter(|e| e.timed_out()).collect();
    if !timed_out.is_empty() {
        return Some(
            PackError::new(
                format!(
                    "{label} failed, but these tests of the run failed at the time limit of pytest-timeout: {}. A timeout is not proof of missing behaviour.",
                    listed(&timed_out)
                ),
                "Make the named tests fail fast for the missing behaviour, not by waiting for a time limit. Commit only the test files, then call done.",
            )
            .with_cause("test-timed-out"),
        );
    }
    let errors: Vec<&Entry> = found.iter().filter(|e| !e.failed).collect();
    if !errors.is_empty() {
        return Some(
            PackError::new(
                format!(
                    "{label} failed with collection, import or setup errors, not with a failed test of the run: {}. Such an error proves nothing about the missing behaviour.",
                    listed(&errors)
                ),
                "Make a test of the run fail in its own body. Import code that does not exist yet inside the test function, not at the top of the file, so that pytest still collects the file. Fix a missing fixture or a broken conftest.py. When the error comes from the environment, such as a package that is not installed, tell the owner. Commit only the test files, then call done.",
            )
            .with_cause("test-failed"),
        );
    }
    let outside: Vec<&Entry> = failures
        .iter()
        .copied()
        .filter(|e| !e.in_run(run_files))
        .collect();
    if !outside.is_empty() {
        return Some(
            PackError::new(
                format!(
                    "{label} failed, but no test that this run wrote or changed failed. Only these tests failed, and they are not part of this run: {}. Their failure does not prove that the behaviour is missing.",
                    listed(&outside)
                ),
                "Make one of the run's tests fail for the missing behaviour. Do not change the unrelated tests. Commit only the test files, then call done.",
            )
            .with_cause("test-failed-outside-run"),
        );
    }
    if !own.is_empty() {
        return Some(
            PackError::new(
                format!(
                    "{label} failed only because expected failures passed: {}. An expected failure proves nothing about the missing behaviour.",
                    listed(&own)
                ),
                "Remove the xfail mark from the run's tests, and make a test fail for the missing behaviour. Commit only the test files, then call done.",
            )
            .with_cause("test-failed"),
        );
    }
    Some(
        PackError::new(
            format!(
                "{label} failed with exit code {exit}, but its output has no pytest summary line (`FAILED` or `ERROR`). So the core cannot tell whether a test of the run failed."
            ),
            "Tell the owner. The test command or the pytest config must keep the short test summary of failed tests and errors, so remove an option such as `--no-summary` or `-rN`. An exit code 2, 3 or 4 means that pytest stopped before the tests ran.",
        )
        .with_cause("test-failed"),
    )
}
