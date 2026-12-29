//! The settle time and the drain after a command exits. A manual clock and the
//! [`AfterExit`] hook decide when each window ends, and a fixture process holds the
//! output until the test releases it. No result depends on the speed of the machine.
use super::*;
use std::os::unix::fs::PermissionsExt;

fn script(top: &Path, name: &str, body: &str) {
    let path = top.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn limits() -> Limits {
    // With the manual clock, no real time reaches this limit.
    Limits {
        timeout: Duration::from_secs(600),
        ..Limits::default()
    }
}

#[test]
fn a_process_that_holds_the_output_past_the_settle_time_is_late_output() {
    let top = adlc_conformance::fixture::Scratch::temp("late-output");
    // The background process holds the output until the test releases it.
    script(
        &top,
        "late",
        "(until [ -e release ]; do sleep 0.01; done; echo below) &\necho last >&2\nexit 3",
    );
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let release = top.join("release");
    let ran = with_after_exit(
        move |point| match point {
            AfterExit::Exited => clock.advance(OUTPUT_SETTLE),
            // The drain time does not pass, so ADLC reads until the process ends.
            AfterExit::Settled => std::fs::write(&release, "").unwrap(),
        },
        || run(&top, "./late", &limits()),
    )
    .unwrap();
    assert_eq!(ran.exit, Exit::Code(3));
    assert!(ran.late_output);
    assert_eq!(ran.stderr.as_deref(), Some("last\n"));
    assert!(ran.tail.ends_with("below\n"), "{}", ran.tail);
}

#[test]
fn a_command_that_leaves_a_process_holding_its_output_fails() {
    use std::io::Read;
    let top = adlc_conformance::fixture::Scratch::temp("left-holder");
    let held = top.join("held");
    let made = Command::new("mkfifo").arg(&held).status().unwrap();
    assert!(made.success());
    // The background process keeps the write end of `held` open while it lives. It
    // writes to it only after the test releases it, so a stopped process writes nothing.
    // The command exits after the background process opened `held`.
    script(
        &top,
        "wait",
        "(exec 3>held; touch ready; until [ -e release ]; do sleep 0.01; done; echo escaped >&3) &\nuntil [ -e ready ]; do sleep 0.01; done\nexit 0",
    );
    // Opening a FIFO waits for its writer; reading it ends when the last writer closes.
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        std::fs::File::open(&held)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    });
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let result = with_after_exit(
        move |point| match point {
            AfterExit::Exited => clock.advance(OUTPUT_SETTLE),
            // The drain time passes while the process still holds the output.
            AfterExit::Settled => clock.advance(OUTPUT_DRAIN),
        },
        || run(&top, "./wait", &limits()),
    );
    let error = result.unwrap_err();
    assert!(error.message.contains("holding its output"), "{error}");
    // A process that still ran would now write to `held`.
    std::fs::write(top.join("release"), "").unwrap();
    assert_eq!(
        reader.join().unwrap(),
        "",
        "the output-holding process must be stopped"
    );
}
