//! Mutation reports `not-run` when code uses a changed test file (contract §6, "Mutation:
//! files that are not mutated").
use super::{SIGNATURE, Scenario};
use serde_json::{Value, json};
use std::fs;

/// A run whose change adds `line` to `src/lib.rs` and then the new file `src/tests.rs`, a
/// path that the Rust pack's `testFiles` match.
fn scenario(line: &str) -> Scenario {
    let added = format!("{line}{SIGNATURE}");
    let scenario =
        Scenario::with_lib_change(true, None, None, None, Some((SIGNATURE, added.as_str())));
    fs::write(
        scenario.scratch.path.join("src/tests.rs"),
        "pub fn doubled(value_cents: u32) -> u32 {\n    value_cents * 2\n}\n",
    )
    .unwrap();
    scenario
}

#[test]
fn mutation_reports_not_run_when_code_uses_a_changed_test_file() {
    let scenario = scenario("pub mod tests;\n");
    let totals = scenario.check_totals(true).unwrap();
    let reason = totals["notRun"]
        .as_str()
        .unwrap_or_else(|| panic!("{totals} {}", scenario.report()));
    assert!(
        reason.starts_with(
            "Code uses changed test files: `src/tests.rs` (used by `src/lib.rs`). Mutation does not mutate a test file"
        ) && reason.contains("Move that code to a file outside the test paths"),
        "{reason}"
    );
    assert_eq!(totals["skipped"]["test file that code uses"], 1, "{totals}");
    let report = scenario.report();
    assert!(
        report["skipped"].as_array().unwrap().contains(&json!({
            "file":"src/tests.rs","reason":"test file that code uses","usedBy":"src/lib.rs"
        })),
        "{report}"
    );
    let summary: Value =
        serde_json::from_slice(&fs::read(scenario.state.join("mutation/summary.json")).unwrap())
            .unwrap();
    assert!(
        summary["message"]
            .as_str()
            .unwrap()
            .starts_with("Mutation not run: code uses a changed test file."),
        "{summary}"
    );
    // A cached complete result keeps the not-run reason.
    assert_eq!(scenario.check_totals(true).unwrap()["notRun"], reason);
}

#[test]
fn mutation_passes_when_only_tests_use_a_changed_test_file() {
    let scenario = scenario("#[cfg(test)]\npub mod tests;\n");
    let totals = scenario.check_totals(true).unwrap();
    assert!(totals.get("notRun").is_none(), "{totals}");
    let report = scenario.report();
    assert!(
        report["skipped"]
            .as_array()
            .unwrap()
            .contains(&json!({"file":"src/tests.rs","reason":"test file"})),
        "{report}"
    );
}
