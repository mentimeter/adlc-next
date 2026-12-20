//! The build phase of a test command: the time before its runner printed the first line of a
//! test run (contract, "Mutation: telemetry"). For a compiled language, that time holds the
//! build. The rest of the time runs the tests.
use std::cell::Cell;
use std::time::Duration;

thread_local! {
    /// The build time of the runs since the last [`take`], and whether any run printed a line
    /// that starts its tests.
    static BUILD: Cell<(Duration, bool)> = const { Cell::new((Duration::ZERO, false)) };
}

/// True when `line` shows that the runner starts to run tests, so the build before it ended:
/// Cargo's `Running` and `Doc-tests` lines, libtest's `running <n> tests`, Vitest's `RUN`
/// banner, and Jest's first `PASS` or `FAIL` file line.
pub(crate) fn starts_tests(line: &str) -> bool {
    let line = crate::mutation::test_report::strip_csi(line.trim_end_matches(['\n', '\r']));
    let trimmed = line.trim();
    trimmed
        .strip_prefix("Running ")
        .is_some_and(|rest| !rest.trim().is_empty())
        || trimmed
            .strip_prefix("Doc-tests ")
            .is_some_and(|rest| !rest.trim().is_empty())
        || trimmed
            .strip_prefix("running ")
            .and_then(|rest| rest.strip_suffix(" tests").or(rest.strip_suffix(" test")))
            .is_some_and(|count| !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()))
        || trimmed.starts_with("RUN  v")
        || ["PASS ", "FAIL "]
            .iter()
            .any(|word| trimmed.starts_with(word) && trimmed.len() > word.len())
}

/// Adds the build time of one run that printed a line that starts its tests.
pub(crate) fn add(build: Duration) {
    BUILD.with(|cell| {
        let (sum, _) = cell.get();
        cell.set((sum.saturating_add(build), true));
    });
}

/// The build time of the runs on this thread since the last call, or `None` when no run
/// printed a line that starts its tests. It starts again at zero.
pub(crate) fn take() -> Option<Duration> {
    BUILD.with(|cell| {
        let (sum, seen) = cell.replace((Duration::ZERO, false));
        seen.then_some(sum)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each row: an output line, and whether it starts the tests.
    #[test]
    fn the_first_line_of_a_test_run_ends_the_build_phase() {
        let rows = [
            ("   Compiling shipping v0.0.0 (/repo)", false),
            (
                "    Finished `test` profile [unoptimized + debuginfo] target(s) in 4.20s",
                false,
            ),
            (
                "     Running unittests src/lib.rs (target/debug/deps/shipping-0123)",
                true,
            ),
            (
                "     Running tests/it/main.rs (target/debug/deps/it-0123)\r\n",
                true,
            ),
            ("   Doc-tests shipping", true),
            (
                "\x1b[1m\x1b[32m     Running\x1b[0m tests/a.rs (target/debug/deps/a-1)",
                true,
            ),
            ("     Running", false),
            ("running 12 tests", true),
            ("running 1 test", true),
            ("running many tests", false),
            ("test a ... ok", false),
            (" RUN  v3.2.4 /repo", true),
            ("PASS src/a.test.ts", true),
            ("FAIL src/b.test.ts", true),
            ("PASS", false),
            ("error: could not compile `shipping`", false),
        ];
        for (line, starts) in rows {
            assert_eq!(starts_tests(line), starts, "{line:?}");
        }
        // The build times of several runs, such as the parts of a chain, add up until taken.
        assert_eq!(take(), None);
        add(Duration::from_millis(300));
        add(Duration::from_millis(200));
        assert_eq!(take(), Some(Duration::from_millis(500)));
        assert_eq!(take(), None);
    }
}
