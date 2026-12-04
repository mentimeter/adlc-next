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

/// Output as libtest prints it in quiet mode: one character for each test.
#[test]
fn build_refuses_a_result_that_follows_other_text_on_a_line() {
    // Another program, such as a build script, prints the name of the frozen test with a
    // result after its own text. The frozen test target itself printed nothing.
    let s = cargo_scenario(
        "lines-forged",
        "./cargo test",
        ONE_TEST,
        &[
            "warning: demo@0.1.0: test missing ... ok",
            "latest missing ... ok",
            "running 1 test",
            "test passes ... ok",
            "",
            SUMMARY,
        ],
    );
    refusal(
        steps::build(&s.ctx()),
        "`tests/new.rs`: `./cargo test` printed no result line for the test `missing`.",
    );
}

const QUIET: &[&str] = &["running 1 test", ".", SUMMARY];
/// Output of a target runner that passes without running the test program.
const NOT_RUN: &[&str] = &["     Running tests/new.rs (target/debug/deps/new-0)"];
const QUIET_CONFIG: &str = "[term]\nquiet = true\n";
const RUNNER_CONFIG: &str = "[target.'cfg(all())']\nrunner = \"true\"\n";

fn write_config(s: &Scenario, name: &str, text: &str) {
    std::fs::create_dir_all(s.top.join(".cargo")).unwrap();
    std::fs::write(s.top.join(".cargo").join(name), text).unwrap();
}

#[test]
fn build_refuses_quiet_output_that_the_change_sets() {
    for (label, name) in [
        ("lines-quiet-set", "config.toml"),
        ("lines-quiet-set-old", "config"),
    ] {
        let s = cargo_scenario(label, "./cargo test", ONE_TEST, QUIET);
        write_config(&s, name, QUIET_CONFIG);
        let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
            panic!("quiet output that the change sets must refuse");
        };
        assert!(
            message.contains("`./cargo test` printed no result line for the test `missing`."),
            "{message}"
        );
        assert!(next.contains("the Cargo config (`term.quiet`"), "{next}");
    }
    // Without any config file, output with no result line refuses the same way.
    let s = cargo_scenario("lines-none", "./cargo test", ONE_TEST, QUIET);
    refusal(
        steps::build(&s.ctx()),
        "printed no result line for the test `missing`",
    );
}

#[test]
fn build_refuses_a_target_runner_that_the_change_sets() {
    let s = cargo_scenario("lines-runner-set", "./cargo test", ONE_TEST, NOT_RUN);
    write_config(&s, "config.toml", RUNNER_CONFIG);
    refusal(
        steps::build(&s.ctx()),
        "printed no result line for the test `missing`",
    );
    // Another target that prints its lines does not stand in for the frozen target.
    prints(&s, &["test passes ... ok", SUMMARY]);
    refusal(
        steps::build(&s.ctx()),
        "printed no result line for the test `missing`",
    );
}

#[test]
fn build_keeps_the_exit_code_when_the_run_base_sets_quiet_output_or_a_runner() {
    // The change cannot have set what the run base holds, so it explains output with no
    // result line.
    for (label, text, output) in [
        ("lines-quiet-base", QUIET_CONFIG, QUIET),
        ("lines-runner-base", RUNNER_CONFIG, NOT_RUN),
    ] {
        let s = Scenario::new(label, true, "./cargo test");
        write_config(&s, "config.toml", text);
        evidence_repo::write_executable(&s.top.join("cargo"), "#!/bin/sh\nexit 1\n", 0o755);
        support::commit(&s.top);
        changes::record_base(&s.top, &s.state).unwrap();
        s.red();
        std::fs::write(s.top.join("src/change.rs"), "// Synthetic change.\n").unwrap();
        prints(&s, output);
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{label}");
        // When the command prints result lines, each frozen test still needs its line.
        prints(&s, &["test passes ... ok", SUMMARY]);
        refusal(
            steps::build(&s.ctx()),
            "printed no result line for the test `missing`",
        );
    }
}

#[test]
fn build_refuses_when_the_change_leaves_the_crate_without_a_test_that_prints() {
    // The frozen file is the only test of the package. The change turns its target off,
    // so no target prints a line.
    let s = cargo_scenario(
        "lines-only-target-off",
        "./cargo test -p shipping",
        ONE_TEST,
        &[],
    );
    let manifest = s.top.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    for setting in [
        "autotests = false\n",
        "\n[[test]]\nname = \"new\"\ntest = false\n",
        "\n[[test]]\nname = \"new\"\nharness = false\n",
    ] {
        std::fs::write(&manifest, format!("{text}{setting}")).unwrap();
        refusal(
            steps::build(&s.ctx()),
            "printed no result line for the test `missing`",
        );
    }
}

/// A run base with the member crate `crates/extra`, and a run that froze a test of that crate
/// and then changed code. The test command covers the whole workspace.
fn member_scenario(label: &str) -> Scenario {
    let s = Scenario::new(label, true, "./cargo test --workspace");
    let manifest = s.top.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.ends_with("[workspace]\n"), "{text}");
    std::fs::write(&manifest, format!("{text}members = [\"crates/*\"]\n")).unwrap();
    std::fs::create_dir_all(s.top.join("crates/extra/tests")).unwrap();
    std::fs::write(
        s.top.join("crates/extra/Cargo.toml"),
        "[package]\nname = \"extra\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(s.top.join("crates/extra/src")).unwrap();
    std::fs::write(s.top.join("crates/extra/src/lib.rs"), "").unwrap();
    // The lock file names the member, so that no check of `test-first` writes it.
    let locked = std::process::Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(&s.top)
        .status()
        .unwrap();
    assert!(locked.success());
    evidence_repo::write_executable(&s.top.join("cargo"), "#!/bin/sh\nexit 1\n", 0o755);
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join("crates/extra/tests/new.rs"), ONE_TEST).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("src/change.rs"), "// Synthetic change.\n").unwrap();
    prints(&s, &["test passes ... ok", SUMMARY]);
    s
}

#[test]
fn build_reads_the_workspace_and_the_package_at_the_run_base() {
    let missing = "`crates/extra/tests/new.rs`: `./cargo test --workspace` printed no result line for the test `missing`.";
    // The change takes the crate out of the workspace, so Cargo no longer runs its tests.
    let s = member_scenario("lines-member-excluded");
    let manifest = s.top.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, format!("{text}exclude = [\"crates/extra\"]\n")).unwrap();
    refusal(steps::build(&s.ctx()), missing);
    std::fs::write(
        &manifest,
        text.replace("members = [\"crates/*\"]\n", "members = []\n"),
    )
    .unwrap();
    refusal(steps::build(&s.ctx()), missing);
    // The change gives the crate a workspace of its own, or takes its package name away.
    std::fs::write(&manifest, &text).unwrap();
    let own = s.top.join("crates/extra/Cargo.toml");
    let package = std::fs::read_to_string(&own).unwrap();
    std::fs::write(&own, format!("{package}\n[workspace]\n")).unwrap();
    refusal(steps::build(&s.ctx()), missing);
    std::fs::write(&own, "[lib]\nname = \"extra\"\n").unwrap();
    refusal(steps::build(&s.ctx()), missing);
    // With the manifests of the run base and the line, the build passes.
    std::fs::write(&own, &package).unwrap();
    prints(&s, &["test passes ... ok", "test missing ... ok", SUMMARY]);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn build_reads_a_crate_that_is_new_in_the_run_from_the_working_tree() {
    // The run base holds no manifest of this crate. The run adds the crate and its test.
    let s = Scenario::new("lines-new-crate", true, "./cargo test --workspace");
    evidence_repo::write_executable(&s.top.join("cargo"), "#!/bin/sh\nexit 1\n", 0o755);
    std::fs::create_dir_all(s.top.join("crates/fresh/tests")).unwrap();
    std::fs::write(s.top.join("crates/fresh/tests/new.rs"), ONE_TEST).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(
        s.top.join("crates/fresh/Cargo.toml"),
        "[package]\nname = \"fresh\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    // The working tree does not name the crate as a member yet, so it needs no line.
    prints(&s, &["test passes ... ok", SUMMARY]);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    // As a member in the working tree, its frozen test needs its line.
    let manifest = s.top.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, format!("{text}members = [\"crates/fresh\"]\n")).unwrap();
    refusal(
        steps::build(&s.ctx()),
        "`crates/fresh/tests/new.rs`: `./cargo test --workspace` printed no result line for the test `missing`.",
    );
    prints(&s, &["test passes ... ok", "test missing ... ok", SUMMARY]);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn build_refuses_a_frozen_test_without_a_line_in_a_cut_log() {
    // The command prints more than the log keeps, and the frozen test has no line in the
    // part that the log keeps.
    let s = cargo_scenario("lines-cut", "./cargo test", ONE_TEST, &[]);
    let flood = |first: &str| {
        evidence_repo::write_executable(
            &s.top.join("cargo"),
            &format!(
                "#!/bin/sh\necho '{first}'\nhead -c 1100000 /dev/zero | tr '\\0' 'x'\necho\necho 'test missing ... ok'\nexit 0\n"
            ),
            0o755,
        );
    };
    flood("test passes ... ok");
    let Verdict::NotReady { message, next } = steps::build(&s.ctx()) else {
        panic!("a frozen test without a line in a cut log must refuse");
    };
    assert!(
        message.contains(
            "`tests/new.rs`: `./cargo test` printed no result line for the test `missing` in the first 1 MiB of its output. The output passed that limit, so the core cannot read the rest."
        ),
        "{message}"
    );
    assert!(
        next.contains("The core reads only the first 1 MiB of the output of a test command.")
            && next.contains("Make the command print less than that")
            && next.contains("`test.results`"),
        "{next}"
    );
    // A cut log with the line in the part that the log keeps passes.
    flood("test missing ... ok");
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn build_keeps_the_exit_code_when_it_cannot_read_result_lines() {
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
fn build_refuses_a_package_manifest_that_hides_a_new_script() {
    // The bare form runs the program `vitest` when the package has no script of that name.
    let base = r#"{"scripts":{"lint":"eslint ."}}"#;
    let s = script_scenario("script-hidden", "./pnpm vitest run", base);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let package = s.top.join("package.json");
    let hidden = r#"{"scripts":{"lint":"eslint .","vitest":"true"}}"#;
    // A byte order mark does not hide the new script.
    let mut marked = vec![0xEF, 0xBB, 0xBF];
    marked.extend_from_slice(hidden.as_bytes());
    std::fs::write(&package, &marked).unwrap();
    refusal(steps::build(&s.ctx()), "the change edits that script");
    // A manifest that is not JSON may hide any script.
    std::fs::write(&package, "{\"scripts\":").unwrap();
    refusal(steps::build(&s.ctx()), "is no regular file or is not JSON");
    // A symbolic link to another JSON file may hide any script.
    #[cfg(unix)]
    {
        std::fs::write(s.top.join("other.json"), hidden).unwrap();
        std::fs::remove_file(&package).unwrap();
        std::os::unix::fs::symlink("other.json", &package).unwrap();
        refusal(steps::build(&s.ctx()), "is no regular file or is not JSON");
        std::fs::remove_file(&package).unwrap();
        std::fs::remove_file(s.top.join("other.json")).unwrap();
    }
    // The control: a manifest with a byte order mark and no new script passes.
    let mut marked = vec![0xEF, 0xBB, 0xBF];
    marked.extend_from_slice(base.as_bytes());
    std::fs::write(&package, &marked).unwrap();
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
