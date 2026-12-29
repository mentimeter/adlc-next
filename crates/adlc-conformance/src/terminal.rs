//! Running a program on a terminal in a test, with a deadline.
//!
//! A test that starts ADLC through `script` keeps the standard input of `script` open, as a
//! terminal does. A core that asks a question that the test does not answer then waits without end.
//! The deadline here ends such a test with the output so far.

use std::io::{Read, Write};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// How long a test waits for a program on a terminal.
///
/// A terminal test ends in a few seconds. Mutation gives each mutant max(60 s, 5 × the baseline)
/// before it reports `timeout`. 20 s is far above the normal run time and far below that limit. So
/// a mutant that makes ADLC wait at a prompt fails the test, and mutation reports it `killed`.
pub const TERMINAL_DEADLINE: Duration = Duration::from_secs(20);

/// Kills a process group when a deadline passes before [`GroupDeadline::passed`]. On Windows, it
/// kills the process tree.
pub struct GroupDeadline {
    stop: mpsc::Sender<()>,
    timer: thread::JoinHandle<bool>,
}

impl GroupDeadline {
    /// Starts the timer for the process group `pgid`. On Unix, start the program with
    /// `CommandExt::process_group(0)`, so that its process id names its group.
    ///
    /// The timer reads [`adlc_base::clock`], so a test with a manual clock decides when the
    /// deadline passes.
    pub fn start(pgid: u32, deadline: Duration) -> Self {
        let (stop, stopped) = mpsc::channel::<()>();
        let until = adlc_base::clock::now() + deadline;
        let timer = thread::spawn(adlc_base::clock::carried(move || {
            loop {
                let remaining = until.saturating_duration_since(adlc_base::clock::now());
                if remaining.is_zero() {
                    break;
                }
                match stopped.recv_timeout(adlc_base::clock::poll_slice(remaining)) {
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    _ => return false,
                }
            }
            kill_group(pgid);
            true
        }));
        Self { stop, timer }
    }

    /// Stops the timer. Returns `true` when the deadline passed and the group got `SIGKILL`.
    pub fn passed(self) -> bool {
        drop(self.stop);
        self.timer.join().unwrap_or(true)
    }
}

/// Sends `SIGKILL` to the group `pgid`. The `kill` of the shell sends to a whole group; the
/// standard library cannot.
#[cfg(unix)]
fn kill_group(pgid: u32) {
    let _ = Command::new("/bin/sh")
        .args(["-c", r#"kill -s KILL -- "-$1""#, "kill-group"])
        .arg(pgid.to_string())
        .status();
}

/// Ends the process `pid` and every process that it started.
#[cfg(windows)]
fn kill_group(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/F", "/T", "/PID"])
        .arg(pid.to_string())
        .output();
}

/// Reads a pipe to its end on another thread, so a full pipe never blocks the program.
fn read_all(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    })
}

/// Runs `command` in a process group of its own (on Unix), writes `input` to its standard input, and keeps
/// the standard input open until the program ends, as a terminal does.
///
/// # Panics
///
/// When the program runs longer than `deadline`. Then the whole group gets `SIGKILL`, and the
/// message shows the output so far.
pub fn output_with_open_stdin(command: &mut Command, input: &[u8], deadline: Duration) -> Output {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("cannot start {:?}: {e}", command.get_program()));
    let timer = GroupDeadline::start(child.id(), deadline);
    let stdout = read_all(child.stdout.take().unwrap());
    let stderr = read_all(child.stderr.take().unwrap());
    let mut stdin = child.stdin.take().unwrap();
    // A program that ends before it reads its input closes the pipe. Its output then shows why.
    let _ = stdin.write_all(input);
    let status = child.wait().unwrap();
    drop(stdin);
    // A program that ends but leaves a child that holds its output keeps the readers open.
    // The deadline still stops that child's group, so the readers end in time.
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    let passed = timer.passed();
    let output = Output {
        status,
        stdout,
        stderr,
    };
    assert!(
        !passed,
        "{:?} did not end within {} s, so its process group was killed. It can wait for an answer at a prompt. Its output so far:\nstdout: {}\nstderr: {}",
        command.get_program(),
        deadline.as_secs_f32(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}
