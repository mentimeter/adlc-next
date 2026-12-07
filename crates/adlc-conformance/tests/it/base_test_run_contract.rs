//! Contract: the base test run finds tests that already fail on the run base before a run
//! starts. It only reports: it skips no check, and the gate does not read it.
use adlc_conformance::vectors;
use std::fs;

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

/// The text from `from` to the next heading of the same or a higher level, on one line.
fn section(contract: &str, from: &str, to: &str) -> String {
    let start = contract
        .find(from)
        .unwrap_or_else(|| panic!("contract must have {from}"));
    let end = start
        + contract[start..]
            .find(to)
            .unwrap_or_else(|| panic!("contract must have {to} after {from}"));
    contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn the_base_test_run_reports_before_build_and_skips_no_check() {
    let section = section(
        &contract(),
        "#### The base test run",
        "#### `build`: a failed test command",
    );
    for text in [
        "so the owner hears it before any build work. It only reports: it skips no check, and no answer makes `build` pass without its checks.",
        "`adlc-next doctor --run-base-tests` runs the build test command once, on the tree at `HEAD`",
        "The time limit is the 1500 s step budget of `build`.",
        "The run takes the machine-wide lock of heavy steps (§13).",
        "When `HEAD` moves while the command runs, doctor saves no record and says so.",
        "`<git dir>/adlc-next/base-tests.json`, schema `adlc.base-tests/1`",
        "the duration in seconds and the failed Cargo test targets",
        "`start` copies that record into the run folder when its tree is the tree of the run base.",
        "It names the command, how long it took, and the failed targets",
        "It says which failed targets also failed in the base test run, and which did not.",
        "With no copy, it says that no base test run is recorded and names the doctor flag.",
        "The gate does not read the record, and no check reads it to pass or skip.",
        "The record also holds `packages`: the package of each failed target that Cargo named with `-p`.",
        "The notices name such a target as Cargo does, `-p <package> --test <target>`, so the reader sees which crate failed.",
        "The record also holds `needs_node`: the Node major version from a `needs Node <n> or newer` line in the log of a failed run, or `null`.",
        "The notices then say that the cause can be the Node version on this machine and not the code, and name the version.",
        "A record without `packages`, `needs_node` or `paths` reads as one with none.",
        "`adlc-next doctor --run-base-tests --scope <path>` runs the test command that `build` selects for a change to the given paths instead, by the same scope rules",
        "When the rules select several commands, they run in config order, and the first that does not pass ends the run.",
        "When the rules select `test.command`, the run is a whole run.",
        "The handover of a run with `paths` never says that a test did not fail there",
    ] {
        assert!(section.contains(text), "§6 must say {text}");
    }
}

#[test]
fn the_untouched_test_handover_names_the_base_test_run() {
    let section = section(
        &contract(),
        "#### A test outside the change fails",
        "#### The base test run",
    );
    assert!(
        section.contains(
            "says whether the base test run of the run base failed in the same targets (\"The base test run\"), or that no base test run is recorded;"
        ),
        "§6 handover must name the base test run"
    );
}

#[test]
fn doctor_runs_the_base_tests_only_when_asked_and_says_how_long_first() {
    let doctor = section(
        &contract(),
        "#### Check the setup: `adlc-next doctor`",
        "#### Shell completion",
    );
    for text in [
        "**Base test run.** `adlc-next doctor --run-base-tests` runs the test command once on `HEAD`",
        "so doctor says so before it starts",
        "It stops at the build step limit of <limit>.",
        "`The last base test run here took <duration>.`",
        "already fail before any change.",
        "reads `` `-p <package> --test <target>` ``.",
        "When the log says that a test needs Node `<n>` or newer, the line says that the cause can be the Node version on this machine",
        "A build step has the same limit.",
        "the checkout has uncommitted changes to tracked files",
        "`<command>` is the command that the scope rules selected.",
        "The line names how far the command got, read from its whole output",
        "`To test only what build runs for a change, run adlc-next doctor --run-base-tests --scope <path>.`",
        "`` The last test target that started was `<target>`. <finished> of <started> started test targets finished, and <failure>. ``",
        "`a test failed before the stop`",
        "`no failed test was seen before the stop`",
        "the line says that the core cannot say how far the tests got.",
        "`--scope` needs `--run-base-tests`.",
        "Without the flag, doctor never runs the test command.",
        "The run never fails doctor.",
    ] {
        assert!(doctor.contains(text), "§7.1 doctor must say {text}");
    }
}

#[test]
fn the_machine_lock_is_unlocked_before_its_file_closes() {
    let section = section(&contract(), "## 13. A run's state", "#### The run's writer");
    assert!(
        section.contains("The core unlocks the file before it closes it."),
        "§13 must say the core unlocks the machine lock before it closes the file"
    );
    assert!(
        section.contains("The base test run of `doctor --run-base-tests` (§6) takes the lock too."),
        "§13 must say the base test run takes the machine lock"
    );
}
