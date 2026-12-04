//! A test that lacks a program or a user that file permissions bind skips outside CI, and fails in
//! CI, through `adlc_conformance::test_env::skip`.
use adlc_conformance::test_env::{REQUIRE_ALL, has_program, skip, skip_without_program};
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
