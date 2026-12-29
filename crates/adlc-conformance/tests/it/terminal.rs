//! `terminal::output_with_open_stdin` ends a program that waits at a prompt, with its whole process
//! group, and fails with the output so far.
#![cfg(unix)]

use adlc_conformance::terminal::{TERMINAL_DEADLINE, output_with_open_stdin};
use std::process::Command;
use std::time::{Duration, Instant};

/// What a case expects: the program's stdout when it ends in time, or the text that the failure at
/// the deadline shows.
type Expected = Result<&'static str, &'static str>;

#[test]
fn a_program_that_waits_for_input_fails_at_the_deadline_with_its_output() {
    let wait = Duration::from_secs(1);
    // (case, shell script, input, expected, deadline)
    let cases: [(&str, &str, &[u8], Expected, Duration); 3] = [
        (
            "answered",
            "read line; echo \"got $line\"",
            b"yes\n",
            Ok("got yes"),
            TERMINAL_DEADLINE,
        ),
        ("waits", "echo before; read line", b"", Err("before"), wait),
        // The background `sleep` holds stdout open: only a kill of the whole group ends the read.
        (
            "waits with a child",
            "sleep 600 & echo before; read line",
            b"",
            Err("before"),
            wait,
        ),
    ];
    for (case, script, input, expected, deadline) in cases {
        let started = Instant::now();
        let result = std::panic::catch_unwind(|| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            output_with_open_stdin(&mut command, input, deadline)
        });
        let elapsed = started.elapsed();
        assert!(
            elapsed < deadline + Duration::from_secs(10),
            "{case}: {elapsed:?}"
        );
        match (result, expected) {
            (Ok(output), Ok(stdout)) => {
                assert!(output.status.success(), "{case}: {output:?}");
                assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), stdout);
            }
            (Err(panic), Err(shown)) => {
                let message = panic.downcast_ref::<String>().cloned().unwrap_or_default();
                assert!(
                    message.contains(&format!("did not end within {} s", deadline.as_secs_f32())),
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
