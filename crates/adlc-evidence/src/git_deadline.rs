//! Request-local deadlines for Git commands during phased start.
use std::cell::Cell;
use std::io::{self, Read, Write};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default)]
struct Deadline {
    at: Option<Instant>,
    expired: bool,
}

thread_local! {
    static DEADLINE: Cell<Deadline> = Cell::new(Deadline::default());
}

/// Set an independent deadline scope, restoring the previous scope even on unwind.
pub fn with_git_deadline<T>(deadline: Option<Instant>, f: impl FnOnce() -> T) -> T {
    struct Restore(Deadline);
    impl Drop for Restore {
        fn drop(&mut self) {
            DEADLINE.set(self.0);
        }
    }
    let previous = DEADLINE.replace(Deadline {
        at: deadline,
        expired: false,
    });
    let _restore = Restore(previous);
    f()
}

/// Update the current scope when a new work or publication frame is sent.
pub fn set_git_deadline(deadline: Option<Instant>) {
    let mut state = DEADLINE.get();
    state.at = deadline;
    DEADLINE.set(state);
}

/// The current Git deadline, if the request has one.
pub fn git_deadline() -> Option<Instant> {
    DEADLINE.get().at
}

/// A timed Git read was cut off in the current scope, even if its caller handled its error.
pub fn git_deadline_expired() -> bool {
    DEADLINE.get().expired
}

fn mark_cut_off() {
    let mut state = DEADLINE.get();
    state.expired = true;
    DEADLINE.set(state);
}

fn timed_out() -> io::Error {
    mark_cut_off();
    io::Error::new(io::ErrorKind::TimedOut, "Git deadline expired")
}

/// Run a command with optional stdin. With no deadline, retain normal blocking behavior.
/// With a deadline, drain both output pipes concurrently and kill and reap the child on expiry.
pub fn git_output(command: &mut Command, input: &[u8]) -> io::Result<Output> {
    run(command, input, None)
}

/// Like [`git_output`], but stops reading once stdout holds more than `limit` bytes.
/// Then it kills and reaps the child and returns an error of kind
/// [`io::ErrorKind::FileTooLarge`]. Stderr keeps at most `limit` bytes.
pub fn git_output_limited(command: &mut Command, input: &[u8], limit: usize) -> io::Result<Output> {
    run(command, input, Some(limit))
}

fn too_large(limit: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        format!("Git wrote more than {limit} bytes"),
    )
}

fn run(command: &mut Command, input: &[u8], limit: Option<usize>) -> io::Result<Output> {
    let deadline = git_deadline();
    if deadline.is_none() && limit.is_none() {
        if input.is_empty() {
            return command.output();
        }
        // Callers feeding input must have a deadline; retain the legacy fallback in release builds.
        debug_assert!(input.is_empty(), "Git input requires a deadline");
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let written = child.stdin.take().expect("piped stdin").write_all(input);
        let output = child.wait_with_output()?;
        if output.status.success() {
            written?;
        }
        return Ok(output);
    }
    if let Some(deadline) = deadline {
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let result = (|| {
        /// Reads at most `limit` bytes. With `strict`, more bytes are an error; else
        /// they are dropped. The thread drains the rest, so the child never blocks.
        fn reader(
            mut pipe: impl Read + Send + 'static,
            limit: Option<usize>,
            strict: bool,
        ) -> io::Result<mpsc::Receiver<io::Result<Vec<u8>>>> {
            let (send, receive) = mpsc::channel();
            std::thread::Builder::new().spawn(move || {
                let mut bytes = Vec::new();
                let Some(limit) = limit else {
                    let result = pipe.read_to_end(&mut bytes).map(|_| bytes);
                    let _ = send.send(result);
                    return;
                };
                let take = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
                if let Err(error) = (&mut pipe).take(take).read_to_end(&mut bytes) {
                    let _ = send.send(Err(error));
                    return;
                }
                if bytes.len() <= limit {
                    let _ = send.send(Ok(bytes));
                    return;
                }
                bytes.truncate(limit);
                let _ = send.send(if strict {
                    Err(too_large(limit))
                } else {
                    Ok(bytes)
                });
                let _ = io::copy(&mut pipe, &mut io::sink());
            })?;
            Ok(receive)
        }
        let stdout = reader(child.stdout.take().expect("piped stdout"), limit, true)?;
        let stderr = reader(child.stderr.take().expect("piped stderr"), limit, false)?;
        let stdin = child.stdin.take().expect("piped stdin");
        let written = if input.is_empty() {
            drop(stdin);
            None
        } else {
            let bytes = input.to_vec();
            let (send, receive) = mpsc::channel();
            std::thread::Builder::new().spawn(move || {
                let _ = send.send((&stdin).write_all(&bytes));
            })?;
            Some(receive)
        };
        // Stdout that arrived while the child still ran.
        let mut early = None;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if limit.is_some() && early.is_none() {
                match stdout.try_recv() {
                    Ok(Err(error)) => return Err(error),
                    Ok(Ok(bytes)) => early = Some(bytes),
                    Err(_) => {}
                }
            }
            let pause = Duration::from_millis(5);
            let pause = match deadline {
                Some(deadline) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(timed_out());
                    }
                    pause.min(remaining)
                }
                None => pause,
            };
            std::thread::sleep(pause);
        };
        fn receive<T>(
            channel: mpsc::Receiver<io::Result<T>>,
            deadline: Option<Instant>,
        ) -> io::Result<T> {
            let Some(deadline) = deadline else {
                return channel
                    .recv()
                    .map_err(|_| io::Error::other("Git output reader stopped"))?;
            };
            match channel.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Err(error)) if error.kind() == io::ErrorKind::TimedOut => {
                    mark_cut_off();
                    Err(error)
                }
                Ok(result) => result,
                Err(mpsc::RecvTimeoutError::Timeout) => Err(timed_out()),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    Err(io::Error::other("Git output reader stopped"))
                }
            }
        }
        let stdout = match early {
            Some(bytes) => bytes,
            None => receive(stdout, deadline)?,
        };
        let stderr = receive(stderr, deadline)?;
        if let Some(written) = written
            && let Err(error) = receive(written, deadline)
            && (status.success() || error.kind() == io::ErrorKind::TimedOut)
        {
            return Err(error);
        }
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    })();
    if let Err(error) = &result {
        // try_wait may already have reaped it; wait is still safe in that case.
        if child.kill().is_ok() && deadline.is_some() && error.kind() != io::ErrorKind::FileTooLarge
        {
            mark_cut_off();
        }
        let timed_out = error.kind() == io::ErrorKind::TimedOut;
        if let Err(error) = child.wait()
            && !timed_out
        {
            return Err(error);
        }
    }
    result
}
