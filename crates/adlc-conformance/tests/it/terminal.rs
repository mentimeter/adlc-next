//! `terminal::output_with_open_stdin` ends a program that waits at a prompt, with its whole process
//! group, and fails with the output so far.
#![cfg(unix)]

use adlc_conformance::terminal::output_with_open_stdin;
use std::process::Command;
use std::time::{Duration, Instant};

/// What a case expects: the program's stdout when it ends in time, or the text that the failure at
/// the deadline shows.
type Expected = Result<&'static str, &'static str>;

#[test]
fn a_program_that_waits_for_input_fails_at_the_deadline_with_its_output() {
    // (case, shell script, input, expected)
    let cases: [(&str, &str, &[u8], Expected); 3] = [
        (
            "answered",
            "read line; echo \"got $line\"",
            b"yes\n",
            Ok("got yes"),
        ),
        ("waits", "echo before; read line", b"", Err("before")),
        // The background `sleep` holds stdout open: only a kill of the whole group ends the read.
        (
            "waits with a child",
            "sleep 600 & echo before; read line",
            b"",
            Err("before"),
        ),
    ];
    let deadline = Duration::from_secs(1);
    for (case, script, input, expected) in cases {
        let started = Instant::now();
        let result = std::panic::catch_unwind(|| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            output_with_open_stdin(&mut command, input, deadline)
        });
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(10), "{case}: {elapsed:?}");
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
                assert!(elapsed >= deadline, "{case}: {elapsed:?}");
            }
            (Ok(output), Err(_)) => panic!("{case}: ended without the deadline: {output:?}"),
            (Err(_), Ok(_)) => panic!("{case}: failed at the deadline"),
        }
    }
}
