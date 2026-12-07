//! Contract: at `build`, per-test results prove that each frozen test ran and
//! passed, when its pack names a result format.

use adlc_conformance::vectors;
use std::fs;

fn section<'a>(contract: &'a str, heading: &str) -> &'a str {
    let start = contract
        .find(heading)
        .unwrap_or_else(|| panic!("contract must have {heading}"));
    let section = &contract[start..];
    &section[..section[4..]
        .find("\n#")
        .map_or(section.len(), |end| end + 4)]
}

#[test]
fn contract_describes_per_test_results_at_build() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let results = section(&contract, "#### Per-test results at `build`");
    for text in [
        "The core sets `ADLC_NEXT_TEST_RESULTS` for each test command",
        "`<id>.results` in that folder",
        "outside the\n  working tree",
        "The core refuses when the file exists before the command runs.",
        "It does not follow a symlink",
        "Empty results refuse",
        "only when it is exactly that test's path from the repository top",
        "A case whose paths name no\nfrozen test counts for none.",
        "A missing file adds no test cases.",
        "has no test case in the results, or when one of its cases was skipped or\n  did not pass",
        "A deleted frozen\n  test needs none.",
        "| `skipped` child of a `testcase` | The case was skipped |",
        "| `failure` or `error` child of a `testcase` | The case did not pass |",
        "../conformance/vectors/packs/test-results.jsonl",
        "The shipped Rust and TypeScript packs name no format",
        "With no format, `build` proves the frozen tests from the test command's exit code and from the checks of [frozen tests\nwithout a results file](#frozen-tests-without-a-results-file).",
        "Beyond those checks, a filter or a skip in the command\ncan leave a frozen test out without a refusal.",
        "A repository opts in, per pack, with `test.results` in `.adlc/config.json`",
        "Each key is the id of a shipped pack. Each value is `\"junit\"`",
        "The format replaces the pack's own `test.results` for that pack.",
        "When the\n  file is missing or empty, no case names a frozen test, so `build` refuses.",
        "Without the setting, the default stays the exit code and the checks of \"Frozen tests without a results file\".",
        "`cargo nextest run`",
        "Each value is `\"junit\"`, `\"tap\"` or\n  `\"libtest-json\"`",
        "The core reads TAP (version 13 or 14) like this:",
        "| `# SKIP`, `# SKIPPED` or `# TODO` directive | The case was skipped |",
        "a level of test points with no plan line",
        "The core reads libtest JSON, one JSON object on each line, like this:",
        "| `test` event `ignored` | The case was skipped |",
        "`-Z unstable-options`",
        "The test command must add a `file` field to each `test` event",
    ] {
        assert!(results.contains(text), "section must describe {text:?}");
    }
    let files = section(&contract, "#### Test files and results");
    assert!(
        files.contains(
            "`junit`, `tap`, `libtest-json` or `null`. The core reads all\n  three formats."
        ),
        "11.1 must say which formats the core reads"
    );
    // Build never reuses a quick test rerun, so every build writes its own results.
    let after = section(&contract, "#### Build after the quick test rerun");
    assert!(
        after.contains("Build after review always runs `test.command` itself."),
        "build must run the test command that writes the results"
    );
}
