//! Contract: a test that timed out is not proof, and a core that a check's command
//! started does not wait for the machine-wide lock of the core that runs the check.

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

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

#[test]
fn contract_says_a_timed_out_test_is_not_proof() {
    let contract = contract();
    let section = section(&contract, "#### Tests that timed out");
    for text in [
        "Such a failure is not proof.",
        "`test <name> has been running for over 60 seconds`",
        "`test <name> ... FAILED`",
        "A slow test that passes does not count.",
        "cause `test-timed-out` and freezes nothing",
        "The refusal names the\n  timed-out tests, at most 20.",
        "This only refuses. It never makes a step pass.",
        "../conformance/vectors/test-first/test-timeout.jsonl",
        "`test_first_refuses_tests_that_timed_out_without_freezing`",
        "`a_test_that_timed_out_in_run_b_is_not_proof`",
    ] {
        assert!(section.contains(text), "section must describe {text}");
    }
    let root = vectors::repo_root();
    for (file, name) in [
        (
            "crates/adlc-packs/tests/it/steps.rs",
            "fn test_first_refuses_tests_that_timed_out_without_freezing",
        ),
        (
            "crates/adlc-packs/tests/it/base_proof.rs",
            "fn a_test_that_timed_out_in_run_b_is_not_proof",
        ),
        (
            "crates/adlc-core/tests/it/build_steps.rs",
            "fn a_serve_driven_check_does_not_deadlock_on_the_machine_lock",
        ),
    ] {
        let text = fs::read_to_string(root.join(file)).unwrap();
        assert!(text.contains(name), "{file} must keep {name}");
    }
}

#[test]
fn contract_says_a_nested_core_runs_under_the_outer_lock() {
    let contract = contract();
    for text in [
        "Every command that the core starts gets the environment variable `ADLC_NEXT_MACHINE_LOCK=held`.",
        "A core that\n    starts with this value takes no machine-wide lock",
        "`a_serve_driven_check_does_not_deadlock_on_the_machine_lock`",
    ] {
        assert!(contract.contains(text), "contract must say {text}");
    }
}
