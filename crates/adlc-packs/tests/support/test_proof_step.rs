//! `build` proves that the frozen tests still run when no results file names them
//! (contract §11.1, "Frozen tests without a results file").
#![cfg(unix)]
use super::{Scenario, evidence_repo, refusal, support};
use adlc_packs::{
    changes,
    steps::{self, Verdict},
};

/// A run that froze `tests/new.rs` with `tests`, then changed code. Its fake `cargo` prints
/// `output` and passes.
fn cargo_scenario(label: &str, command: &str, tests: &str, output: &[&str]) -> Scenario {
    let s = Scenario::new(label, true, command);
    let cargo = s.top.join("cargo");
    evidence_repo::write_executable(&cargo, "#!/bin/sh\nexit 1\n", 0o755);
    std::fs::write(s.top.join("tests/new.rs"), tests).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("src/change.rs"), "// Synthetic change.\n").unwrap();
    prints(&s, output);
    s
}

fn prints(s: &Scenario, output: &[&str]) {
    let quoted: Vec<String> = output.iter().map(|line| format!("'{line}'")).collect();
    evidence_repo::write_executable(
        &s.top.join("cargo"),
        &format!("#!/bin/sh\nprintf '%s\\n' {}\nexit 0\n", quoted.join(" ")),
        0o755,
    );
}

const ONE_TEST: &str = "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n";
const SUMMARY: &str = "test result: ok. 1 passed; 0 failed";

#[test]
fn build_refuses_a_frozen_cargo_test_without_a_result_line() {
    // The command passes and prints the tests of another target only, as it does when the
    // change turns the frozen test target off in Cargo.toml.
    let s = cargo_scenario(
        "lines-missing",
        "./cargo test",
        ONE_TEST,
        &["running 1 test", "test passes ... ok", "", SUMMARY],
    );
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("a frozen test without a result line must refuse");
    };
    assert!(
        message.contains("The test output does not show that every frozen test ran")
            && message.contains(
                "`tests/new.rs`: `./cargo test` printed no result line for the test `missing`."
            ),
        "{message}"
    );
    assert!(
        next.contains("`autotests`") && next.contains("Do not change or skip a frozen test"),
        "{next}"
    );
    assert!(!s.state.join("built.json").exists());
    // The same command with the line passes.
    prints(&s, &["test passes ... ok", "test missing ... ok", SUMMARY]);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn build_refuses_a_frozen_cargo_test_that_the_output_reports_as_ignored() {
    let s = cargo_scenario(
        "lines-ignored",
        "./cargo test --no-fail-fast",
        ONE_TEST,
        &["test missing ... ignored", SUMMARY],
    );
    refusal(
        steps::build(&s.ctx()),
        "`./cargo test --no-fail-fast` reports the test `missing` as ignored.",
    );
}

#[test]
fn build_needs_no_result_line_for_a_test_that_the_frozen_file_ignores_or_gates() {
    let tests = "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n\n#[test]\n#[ignore = \"slow\"]\nfn slow() {}\n\n#[cfg(windows)]\n#[test]\nfn other_platform() {}\n\nmod api {\n    #[test]\n    fn nested() {}\n}\n";
    let s = cargo_scenario(
        "lines-knowable",
        "./cargo test",
        tests,
        &[
            "test api::nested ... ok",
            "test missing ... ok",
            "test slow ... ignored, slow",
            "test result: ok. 2 passed; 0 failed; 1 ignored",
        ],
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    // A test in an inline module needs its line too.
    prints(&s, &["test missing ... ok", "test slow ... ignored, slow"]);
    refusal(
        steps::build(&s.ctx()),
        "printed no result line for the test `api::nested`",
    );
}

#[test]
fn build_keeps_the_exit_code_when_it_cannot_read_result_lines() {
    // Quiet output from the Cargo config or the environment has no result lines.
    let s = cargo_scenario("lines-none", "./cargo test", ONE_TEST, &["..", SUMMARY]);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    // A command that asks for quiet output, names a target or selects another package is
    // not a plain `cargo test` that must print the frozen test.
    for (label, command) in [
        ("lines-quiet", "./cargo test -q"),
        ("lines-target", "./cargo test --lib"),
        ("lines-package", "./cargo test -p other"),
        ("lines-nextest", "./cargo nextest run"),
    ] {
        let s = cargo_scenario(label, command, ONE_TEST, &["test passes ... ok", SUMMARY]);
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{command}");
    }
}

#[test]
fn build_needs_no_result_line_when_the_base_manifest_sets_its_test_targets() {
    // Cargo does not find the targets of this crate by file name, so the core cannot tell
    // under which name a test of the frozen file runs.
    let s = Scenario::new("lines-custom-targets", true, "./cargo test");
    let manifest = s.top.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("publish = false\n"));
    std::fs::write(
        &manifest,
        text.replace("publish = false\n", "publish = false\nautotests = false\n"),
    )
    .unwrap();
    evidence_repo::write_executable(&s.top.join("cargo"), "#!/bin/sh\nexit 1\n", 0o755);
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s.red();
    std::fs::write(s.top.join("src/change.rs"), "// Synthetic change.\n").unwrap();
    prints(&s, &["test passes ... ok", SUMMARY]);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn build_refuses_when_the_change_turns_the_frozen_test_target_off() {
    // The base manifest lets Cargo find the target by its file name. The change then sets
    // `autotests`, and the frozen test prints no line.
    let s = cargo_scenario(
        "lines-target-off",
        "./cargo test",
        ONE_TEST,
        &["test passes ... ok", SUMMARY],
    );
    let manifest = s.top.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("publish = false\n"));
    std::fs::write(
        &manifest,
        text.replace("publish = false\n", "publish = false\nautotests = false\n"),
    )
    .unwrap();
    refusal(
        steps::build(&s.ctx()),
        "printed no result line for the test `missing`",
    );
}

#[test]
fn a_flaky_pass_reads_the_result_lines_of_the_whole_command_run() {
    // The first run stops at a failed unit test outside the change. The frozen test ran
    // only in the run of the whole command that follows.
    let again = |lines: &str| format!("printf '%s\\n' {lines}; exit 0");
    let s = super::unit_flaky_scenario(
        "lines-flaky",
        &["lock::tests::free"],
        "echo 'test result: ok. 1 passed'; exit 0",
        &again("'test lock::tests::free ... ok' 'test missing ... ok'"),
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let s = super::unit_flaky_scenario(
        "lines-flaky-missing",
        &["lock::tests::free"],
        "echo 'test result: ok. 1 passed'; exit 0",
        &again("'test lock::tests::free ... ok'"),
    );
    refusal(
        steps::build(&s.ctx()),
        "printed no result line for the test `missing`",
    );
}

#[test]
fn a_reused_review_rerun_proves_the_frozen_tests_from_its_own_log() {
    let s = cargo_scenario("lines-reused", "./cargo test", ONE_TEST, &[SUMMARY]);
    // The command must not run again: the build reuses the review rerun.
    evidence_repo::write_executable(&s.top.join("cargo"), "#!/bin/sh\nexit 1\n", 0o755);
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let save = || {
        adlc_packs::review_rerun::save(
            &s.top,
            &s.state,
            &adlc_packs::review_rerun::FullRerun {
                step: "review",
                round: 1,
                tree: &tree,
                command: "./cargo test",
            },
        )
        .unwrap();
    };
    let log = s.state.join("output/review/test-1.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "test passes ... ok\n").unwrap();
    save();
    refusal(
        steps::build_full(&s.ctx()),
        "printed no result line for the test `missing`",
    );
    std::fs::write(&log, "test passes ... ok\ntest missing ... ok\n").unwrap();
    save();
    assert_eq!(steps::build_full(&s.ctx()), Verdict::Pass);
    assert!(
        adlc_packs::review_rerun::reused(&s.state)
            .unwrap()
            .is_some()
    );
}

/// A run whose test command is a fake package manager. The run base holds `package`. The
/// run froze its tests, then changed code, and the command passes.
fn script_scenario(label: &str, command: &str, package: &str) -> Scenario {
    let s = Scenario::new(label, true, command);
    let manager = command.split(' ').next().unwrap();
    evidence_repo::write_executable(&s.top.join(manager), "#!/bin/sh\nexit 1\n", 0o755);
    std::fs::write(s.top.join("package.json"), package).unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s.red();
    std::fs::write(s.top.join("src/change.rs"), "// Synthetic change.\n").unwrap();
    evidence_repo::write_executable(&s.top.join(manager), "#!/bin/sh\nexit 0\n", 0o755);
    s
}

#[test]
fn build_refuses_a_changed_script_behind_the_test_command() {
    let base = r#"{"scripts":{"test":"vitest run","lint":"eslint ."}}"#;
    let s = script_scenario("script-changed", "./npm test", base);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let package = s.top.join("package.json");
    // The script now leaves the frozen tests out.
    std::fs::write(
        &package,
        r#"{"scripts":{"test":"vitest run --exclude src/new.test.ts","lint":"eslint ."}}"#,
    )
    .unwrap();
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("a changed test script must refuse");
    };
    assert!(
        message.contains(
            "The test command `./npm test` runs the script `test` of `package.json`, and the change edits that script."
        ),
        "{message}"
    );
    assert!(
        next.contains("Restore the script `test` in `package.json` to its text at the run base")
            && next.contains("the owner changes it on the base branch"),
        "{next}"
    );
    // A removed script refuses too.
    std::fs::write(&package, r#"{"scripts":{"lint":"eslint ."}}"#).unwrap();
    refusal(steps::build(&s.ctx()), "the change edits that script");
    // Another script and other fields can change.
    std::fs::write(
        &package,
        r#"{"name":"demo","scripts":{"lint":"eslint src","test":"vitest run"}}"#,
    )
    .unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn build_allows_a_test_script_that_the_run_base_does_not_hold() {
    // The base has no such script, so no earlier text can be kept.
    let s = script_scenario("script-added", "./npm run test:unit", r#"{"scripts":{}}"#);
    std::fs::write(
        s.top.join("package.json"),
        r#"{"scripts":{"test:unit":"vitest run"}}"#,
    )
    .unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn build_refuses_a_new_script_that_replaces_the_program_of_the_test_command() {
    // `pnpm vitest` runs the program `vitest` until a script takes that name.
    let s = script_scenario("script-shadow", "./pnpm vitest run", r#"{"scripts":{}}"#);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    std::fs::write(
        s.top.join("package.json"),
        r#"{"scripts":{"vitest":"node -e 0"}}"#,
    )
    .unwrap();
    refusal(
        steps::build(&s.ctx()),
        "runs the script `vitest` of `package.json`",
    );
}
