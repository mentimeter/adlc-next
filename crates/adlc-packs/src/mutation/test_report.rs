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
    use super::reports_failed_test;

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
