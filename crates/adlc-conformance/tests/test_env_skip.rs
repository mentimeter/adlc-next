//! A test that lacks a program or a user that file permissions bind skips outside CI, and fails in
//! CI, through `adlc_conformance::test_env::skip`.
use adlc_conformance::test_env::{
    NO_SCRIPT_ON_WINDOWS, REQUIRE_ALL, has_program, skip, skip_without_program, skip_without_script,
};
use std::process::{Command, Output};

const CHILD: &str = "ADLC_TEST_SKIP_CHILD";

/// Runs only in a child process that the tests below start.
#[test]
fn skipping_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    skip("skipping child", "the program `absent`", "Install it.");
}

fn child(env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "skipping_child", "--nocapture"])
        .env(CHILD, "1")
        .env_remove("CI")
        .env_remove(REQUIRE_ALL);
    for (name, value) in env {
        command.env(name, value);
    }
    command.output().unwrap()
}

#[test]
fn skip_prints_why_outside_ci() {
    let output = child(&[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("Skipping skipping child: it needs the program `absent`. Install it."),
        "{stderr}"
    );
}

#[test]
fn skip_fails_when_ci_is_set() {
    for env in [[("CI", "true")], [(REQUIRE_ALL, "1")]] {
        let output = child(&env);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{env:?}: {stderr}");
        assert!(
            stderr
                .contains("skipping child needs the program `absent`, and this CI run requires it"),
            "{env:?}: {stderr}"
        );
        assert!(!stderr.contains("Skipping "), "{env:?}: {stderr}");
    }
}

const SCRIPT_CHILD: &str = "ADLC_TEST_SKIP_SCRIPT_CHILD";

/// Runs only in a child process that the tests below start.
#[test]
fn script_child() {
    if std::env::var_os(SCRIPT_CHILD).is_none() {
        return;
    }
    assert!(skip_without_script("script child"));
}

/// The script child, in CI and with a `PATH` where no program is found.
fn script_child_in_ci() -> Output {
    let empty = std::env::temp_dir().join(format!("adlc-no-programs-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "script_child", "--nocapture"])
        .env(SCRIPT_CHILD, "1")
        .env("CI", "true")
        .env("PATH", &empty)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&empty).unwrap();
    output
}

#[cfg(unix)]
#[test]
fn a_missing_script_fails_in_ci_on_unix() {
    let output = script_child_in_ci();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("script child needs the program `script`, and this CI run requires it"),
        "{stderr}"
    );
    assert!(!stderr.contains(NO_SCRIPT_ON_WINDOWS), "{stderr}");
}

#[cfg(windows)]
#[test]
fn windows_skips_a_script_test_by_design_also_in_ci() {
    let output = script_child_in_ci();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("Skipping script child: {NO_SCRIPT_ON_WINDOWS}")),
        "{stderr}"
    );
}

#[test]
fn a_present_program_does_not_skip() {
    assert!(has_program("git", &["--version"]));
    assert!(!skip_without_program(
        "a present program",
        "git",
        &["--version"],
        "Install git."
    ));
    let absent = ["adlc", "absent", "program"].join("-");
    assert!(!has_program(&absent, &[]));
}
