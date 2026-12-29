//! `terminal::output_with_open_stdin` ends a program that waits at a prompt, with its whole process
//! group, and fails with the output so far.
#![cfg(unix)]

use adlc_base::clock;
use adlc_conformance::fixture::Scratch;
use adlc_conformance::terminal::output_with_open_stdin;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// What a case expects: the program's stdout when it ends in time, or the text that the failure at
/// the deadline shows.
type Expected = Result<&'static str, &'static str>;

#[test]
fn a_program_that_waits_for_input_fails_at_the_deadline_with_its_output() {
    // The deadline reads a manual clock. A helper thread moves it past the deadline only after a
    // program that waits writes its ready file, so a busy machine cannot end a case early or late.
    // (case, shell script, input, expected); `$1` is the ready file.
    let cases: [(&str, &str, &[u8], Expected); 3] = [
        (
            "answered",
            "read line; echo \"got $line\"",
            b"yes\n",
            Ok("got yes"),
        ),
        (
            "waits",
            "echo before; : > \"$1\"; read line",
            b"",
            Err("before"),
        ),
        // The background `sleep` holds stdout open: only a kill of the whole group ends the read.
        (
            "waits with a child",
            "sleep 600 & echo before; : > \"$1\"; read line",
            b"",
            Err("before"),
        ),
    ];
    let deadline = Duration::from_secs(1);
    let scratch = Scratch::temp("terminal-deadline");
    for (case, script, input, expected) in cases {
        let manual = clock::Manual::new();
        let _clock = manual.install();
        let ready = scratch.path().join(format!("{case}.ready"));
        let helper = expected.is_err().then(|| {
            let (manual, ready) = (manual.clone(), ready.clone());
            std::thread::spawn(move || advance_when_ready(&manual, &ready, deadline))
        });
        let started = Instant::now();
        let clock_started = clock::now();
        let result = std::panic::catch_unwind(|| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script, "terminal-case"]).arg(&ready);
            output_with_open_stdin(&mut command, input, deadline)
        });
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(10), "{case}: {elapsed:?}");
        if let Some(helper) = helper {
            helper.join().unwrap();
        }
        match (result, expected) {
            (Ok(output), Ok(stdout)) => {
                assert!(output.status.success(), "{case}: {output:?}");
                assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), stdout);
            }
            (Err(panic), Err(shown)) => {
                let message = panic.downcast_ref::<String>().cloned().unwrap_or_default();
                assert!(
                    message.contains("did not end within 1 s"),
                    "{case}: {message}"
                );
                assert!(message.contains(shown), "{case}: {message}");
                let waited = clock::since(clock_started);
                assert!(waited >= deadline, "{case}: {waited:?}");
            }
            (Ok(output), Err(_)) => panic!("{case}: ended without the deadline: {output:?}"),
            (Err(_), Ok(_)) => panic!("{case}: failed at the deadline"),
        }
    }
}

/// Moves `manual` forward by `by` after the program writes `ready`. It gives up after 10 s of
/// real time, so a program that never gets ready fails the case instead of hanging it.
fn advance_when_ready(manual: &clock::Manual, ready: &Path, by: Duration) {
    let started = Instant::now();
    while !ready.exists() && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
    manual.advance(by);
}
