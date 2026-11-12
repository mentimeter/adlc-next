#[path = "support/repo.rs"]
mod fixtures;

#[cfg(unix)]
#[test]
fn command_timeout_kills_a_sleeping_child_and_names_the_budget() {
    use std::{
        process::Command,
        time::{Duration, Instant},
    };
    let started = Instant::now();
    let error = fixtures::run_command(Command::new("sleep").arg("5"), &[], Duration::from_secs(1))
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    let message = error.to_string();
    assert!(
        message.contains("sleep 5")
            && message.contains("1s")
            && message.contains("killed and reaped"),
        "{message}"
    );
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn isolated_rejects_a_missing_test_name() {
    let result = std::panic::catch_unwind(|| fixtures::isolated("nonexistent-signing-test"));
    assert!(
        result.is_err(),
        "an isolated child that ran zero tests must fail"
    );
}

#[cfg(unix)]
#[test]
fn command_capture_handles_stdout_and_stderr_larger_than_pipe_buffers() {
    let output = fixtures::run_command(
        std::process::Command::new("sh").args(["-c", "dd if=/dev/zero bs=1048576 count=1 2>/dev/null; dd if=/dev/zero bs=1048576 count=1 1>&2 2>/dev/null"]),
        &[], fixtures::COMMAND_TIMEOUT,
    ).unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout.len(), 1048576);
    assert_eq!(output.stderr.len(), 1048576);
}
