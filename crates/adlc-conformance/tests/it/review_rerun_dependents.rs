//! Contract: a test scope can name the scopes that depend on it, and the quick test
//! rerun before re-review also runs those dependents. The behaviour checks are
//! `review_rerun_also_runs_the_dependents_of_a_covering_scope` in
//! `crates/adlc-core/tests/it/review.rs` and the dependents checks in
//! `crates/adlc-packs/tests/it/config.rs`.

use adlc_conformance::vectors;
use std::fs;

fn section<'a>(contract: &'a str, heading: &str) -> &'a str {
    let start = contract
        .find(heading)
        .unwrap_or_else(|| panic!("contract must have the section {heading}"));
    let section = &contract[start..];
    &section[..section[4..]
        .find("\n#")
        .map_or(section.len(), |end| end + 4)]
}

#[test]
fn contract_describes_scope_dependents() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let settings = section(&contract, "#### Repository `test` settings");
    for text in [
        "`name`: a nonempty string, unique among the scopes",
        "`dependents`: a list of the names of other scopes",
        "refuses a `dependents` name that no scope has, a repeated `name`, and dependents that form a cycle",
        "A scope that names itself is a cycle.",
    ] {
        assert!(settings.contains(text), "settings must describe {text}");
    }
    let rerun = section(&contract, "#### Quick test rerun before re-review");
    for text in [
        "It then adds each scope that a selected scope names in\n  `dependents`, until no scope is added",
        "Each scope is selected at most once, so the walk ends.",
        "Without `dependents`, the core runs only the covering scopes.",
    ] {
        assert!(rerun.contains(text), "the quick rerun must describe {text}");
    }
}
