//! Conservative evidence from this command's output, never saved result files.

pub(super) fn reports_failed_test(output: &str) -> bool {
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
    // Truncated output and unknown reporters fall back to syntaxCheck.
    false
}
