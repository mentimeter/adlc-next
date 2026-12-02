//! Conservative evidence from this command's output, never saved result files.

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
            .find(|line| !line.trim().is_empty())
            .is_some_and(|line| line.trim().starts_with("RUN  v"))
        || lines.iter().any(|line| {
            let line = line.trim();
            line.contains("Failed Suites ")
                || line.starts_with("Errors ")
                || (line.starts_with("Type Errors ") && line.contains("failed"))
                || [
                    "Transform failed",
                    "SyntaxError",
                    "Failed to load url",
                    "Failed to resolve import",
                    "Cannot find module",
                    "Failed to parse source",
                    "Parse failure",
                    ": ERROR: ",
                ]
                .iter()
                .any(|error| line.contains(error))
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
    let mut headers = 0;
    let mut needs_assertion = false;
    for line in &lines[section + 1..index] {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("FAIL  ") && line.contains(" > ") {
            headers += 1;
            needs_assertion = true;
        } else if needs_assertion {
            // `.resolves` and `.not.toThrow()` wrap a load failure in an AssertionError.
            if !line.starts_with("AssertionError:")
                || line.contains("promise rejected")
                || line.contains("was thrown")
            {
                return false;
            }
            needs_assertion = false;
        }
    }
    headers == failed && !needs_assertion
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

/// The one test file that a verified vitest assertion report names in every
/// `FAIL` header. Several files, or any report that is not a verified assertion
/// failure, give none.
pub(crate) fn killing_file(output: &str) -> Option<adlc_mutator::TestFile> {
    let lines = output.lines().collect::<Vec<_>>();
    if !vitest_failed(&lines) {
        return None;
    }
    let mut files = lines.iter().map(|line| strip_csi(line)).filter_map(|line| {
        let header = line.trim().strip_prefix("FAIL  ")?;
        let (label, _) = header.split_once(" > ")?;
        Some(test_file(label))
    });
    let first = files.next()??;
    files
        .all(|file| file.as_ref() == Some(&first))
        .then_some(first)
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
    use super::{executed_files, killing_file, reports_failed_test};
    use adlc_mutator::TestFile;

    fn file(file: &str, project: Option<&str>) -> TestFile {
        TestFile {
            file: file.into(),
            project: project.map(Into::into),
        }
    }

    #[test]
    fn killing_file_needs_one_file_in_a_verified_assertion_report() {
        let valid = "RUN  v3.2.4\nFailed Tests 1\nFAIL  src/a.test.ts > doubles\nAssertionError: unequal\nTest Files  1 failed (1)\nTests  1 failed (1)";
        assert_eq!(killing_file(valid), Some(file("src/a.test.ts", None)));
        assert_eq!(
            killing_file(&valid.replace("FAIL  src", "FAIL  |unit| src")),
            Some(file("src/a.test.ts", Some("unit")))
        );
        assert_eq!(
            killing_file(&valid.replace("FAIL  ", "\x1b[41m\x1b[1m FAIL \x1b[22m\x1b[49m ")),
            Some(file("src/a.test.ts", None))
        );
        let same = "RUN  v3.2.4\nFailed Tests 2\nFAIL  src/a.test.ts > first\nFAIL  src/a.test.ts > second\nAssertionError: unequal\nTest Files  1 failed (1)\nTests  2 failed (2)";
        assert_eq!(killing_file(same), Some(file("src/a.test.ts", None)));
        for report in [
            same.replace(
                "FAIL  src/a.test.ts > second",
                "FAIL  src/b.test.ts > second",
            ),
            same.replace(
                "FAIL  src/a.test.ts > second",
                "FAIL  |other| src/a.test.ts > second",
            ),
            valid.replace("AssertionError:", "Error:"),
            valid.replace("RUN  v3.2.4\n", ""),
            valid.replace("src/a.test.ts", "|| src/a.test.ts"),
        ] {
            assert_eq!(killing_file(&report), None, "{report}");
        }
    }

    #[test]
    fn spoofed_file_line_and_multi_file_fail_header_record_unknown() {
        // A test that prints a file line of its own cannot add a file.
        let report = include_str!("../../tests/fixtures/vitest-3.2.4-related-pass.txt")
            .replace(
                " ↓ src/c.test.ts",
                "stdout | src/a.test.ts > doubles\n ✓ src/killer.test.ts (1 test) 0ms\n\n ↓ src/c.test.ts",
            );
        assert_eq!(executed_files(&report), None);
        // Assertion failures in two files kill the mutant, but name no single file.
        let two = "RUN  v3.2.4\nFailed Tests 2\nFAIL  src/a.test.ts > first\nAssertionError: unequal\nFAIL  src/b.test.ts > second\nAssertionError: unequal\nTest Files  2 failed (2)\nTests  2 failed (2)";
        assert!(reports_failed_test(two));
        assert_eq!(killing_file(two), None);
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
}
