#![cfg(unix)]
mod support;
use adlc_packs::command::{Exit, Limits, run};
use std::time::Duration;

#[test]
fn whitespace_environment_cwd_stdin_and_exit_code() {
    let top = support::scratch("command");
    let result = run(
        &top,
        "  FIXTURE_VALUE=hello   printenv FIXTURE_VALUE  ",
        &Limits::default(),
    )
    .unwrap();
    assert!(result.passed());
    assert_eq!(result.tail, "hello\n");
    assert_eq!(
        run(&top, "test -f missing", &Limits::default())
            .unwrap()
            .exit,
        Exit::Code(1)
    );
    let cwd = run(&top, "pwd", &Limits::default()).unwrap();
    assert_eq!(
        std::path::Path::new(cwd.tail.trim())
            .canonicalize()
            .unwrap(),
        top.canonicalize().unwrap()
    );
    assert!(run(&top, "cat", &Limits::default()).unwrap().passed());
}

#[test]
fn shell_syntax_and_missing_program_are_refused_before_execution() {
    let top = support::scratch("shell");
    for character in "|&;<>()$`'\"\\*?~\n\r".chars() {
        let command = format!("touch marker {character}");
        let error = run(&top, &command, &Limits::default()).unwrap_err();
        assert!(!error.next.is_empty());
        assert!(!top.join("marker").exists(), "{character:?}");
    }
    for command in ["", "A=value", "# comment", "adlc-fixture-no-such-program"] {
        assert!(run(&top, command, &Limits::default()).is_err(), "{command}");
    }
}

#[test]
fn timeout_kills_the_process_group() {
    use std::os::unix::fs::PermissionsExt;
    let top = support::scratch("timeout");
    let script = top.join("wait");
    std::fs::write(&script, "#!/bin/sh\n(sleep 2; touch escaped) &\nwait\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let limits = Limits {
        timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let ran = run(&top, "./wait", &limits).unwrap();
    assert_eq!(ran.exit, Exit::TimedOut);
    assert!(ran.took < Duration::from_secs(2));
    std::thread::sleep(Duration::from_secs(2));
    assert!(!top.join("escaped").exists());
}

#[test]
fn output_tail_and_log_are_bounded_and_preserve_the_end() {
    let top = support::scratch("output");
    let log = top.join("output/run.log");
    let limits = Limits {
        tail_bytes: 32,
        log: Some(log.clone()),
        ..Limits::default()
    };
    let ran = run(&top, "seq 1 400000", &limits).unwrap();
    assert!(ran.passed());
    assert!(ran.tail.len() <= 32);
    assert!(ran.tail.ends_with("400000\n"));
    assert_eq!(std::fs::metadata(log).unwrap().len(), 1024 * 1024);
}

#[test]
fn git_environment_is_removed_even_from_leading_assignments() {
    let top = support::scratch("git-env");
    let limits = Limits {
        tail_bytes: 1024 * 1024,
        ..Limits::default()
    };
    let ran = run(
        &top,
        "GIT_DIR=elsewhere GIT_WORK_TREE=elsewhere GIT_INDEX_FILE=elsewhere /usr/bin/env",
        &limits,
    )
    .unwrap();
    for key in ["GIT_DIR=", "GIT_WORK_TREE=", "GIT_INDEX_FILE="] {
        assert!(
            !ran.tail.lines().any(|line| line.starts_with(key)),
            "{}",
            ran.tail
        );
    }
}
