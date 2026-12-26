//! Request-local deadlines for Git commands during phased start.
use crate::clock;
use std::cell::Cell;
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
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

/// Global options of git that take the next argument as their value.
const VALUED: &[&str] = &[
    "-c",
    "-C",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--config-env",
];

/// The arguments of git from its subcommand on, after the global options.
fn subcommand_args<'a>(args: impl IntoIterator<Item = &'a OsStr>) -> Vec<Option<&'a str>> {
    let mut args = args.into_iter().map(OsStr::to_str).peekable();
    while let Some(Some(arg)) = args.peek() {
        if !arg.starts_with('-') {
            break;
        }
        if VALUED.contains(arg) {
            args.next();
        }
        args.next();
    }
    args.collect()
}

/// Whether `command` runs a git subcommand that talks to a remote: `ls-remote`, `fetch` or
/// `push`. Such a git starts helpers, such as `git-remote-https`, that a stop must also end.
fn network(command: &Command) -> bool {
    matches!(
        subcommand_args(command.get_args()).first(),
        Some(Some("ls-remote" | "fetch" | "push"))
    )
}

/// The one way to run git with optional stdin and the request deadline.
///
/// A thread feeds stdin while two threads drain stdout and stderr, so a large input batch
/// cannot fill both pipes and stall. With a deadline, the child is killed and reaped when it
/// expires. A network git (`ls-remote`, `fetch` or `push`) with a deadline or a limit starts in
/// a process tree of its own ([`crate::process_tree`]): a kill ends its helpers too, and so does
/// the end of the core. Without input, a deadline or a limit, it is a plain `Command::output`.
pub fn git_output(command: &mut Command, input: &[u8]) -> io::Result<Output> {
    run_git(command, input, None, git_deadline())
}

/// Like [`git_output`], but never cut off by the request deadline. Use it only for a git
/// write that must not stop half done, such as a push or a ref update.
pub fn git_output_untimed(command: &mut Command, input: &[u8]) -> io::Result<Output> {
    run_git(command, input, None, None)
}

/// Like [`git_output`], but stops reading once stdout holds more than `limit` bytes.
/// Then it kills and reaps the child and returns an error of kind
/// [`io::ErrorKind::FileTooLarge`]. Stderr keeps at most `limit` bytes.
pub fn git_output_limited(command: &mut Command, input: &[u8], limit: usize) -> io::Result<Output> {
    run_git(command, input, Some(limit), git_deadline())
}

fn too_large(limit: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        format!("Git wrote more than {limit} bytes"),
    )
}

/// The exit status of `child`, whose output pipes have closed. Without a deadline, a plain wait.
/// With one, a short poll: git ends right after it closes its output, so the first checks find
/// it, and the deadline cuts off a git that keeps running.
fn exit_status(child: &mut Child, deadline: Option<Instant>) -> io::Result<ExitStatus> {
    let Some(deadline) = deadline else {
        return child.wait();
    };
    let mut pause = Duration::from_micros(100);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let remaining = deadline.saturating_duration_since(clock::now());
        if remaining.is_zero() {
            return Err(timed_out());
        }
        std::thread::sleep(clock::poll_slice(pause.min(remaining)));
        pause = (pause * 2).min(Duration::from_millis(5));
    }
}

pub fn run_git(
    command: &mut Command,
    input: &[u8],
    limit: Option<usize>,
    deadline: Option<Instant>,
) -> io::Result<Output> {
    if deadline.is_none() && limit.is_none() && input.is_empty() {
        return command.output();
    }
    // A network git that the core may stop runs in a tree of its own, so a stop, or the end of
    // the core, also ends the helpers that it starts. A git that the core waits for to the end
    // stays in the core's process group: a push finishes, and git can prompt in a terminal.
    let network = (deadline.is_some() || limit.is_some()) && network(command);
    if let Some(deadline) = deadline {
        if clock::now() >= deadline {
            return Err(timed_out());
        }
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (mut child, tree) = if network {
        let (child, tree) = crate::process_tree::spawn(command)?;
        (child, Some(tree))
    } else {
        (command.spawn()?, None)
    };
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
        // Wait on the output itself: both pipes close when git ends, so the readers wake this
        // thread at once. A reader error, such as more stdout than `limit`, stops the wait early.
        let stdout = receive(stdout, deadline)?;
        let stderr = receive(stderr, deadline)?;
        let status = exit_status(&mut child, deadline)?;
        fn receive<T>(
            channel: mpsc::Receiver<io::Result<T>>,
            deadline: Option<Instant>,
        ) -> io::Result<T> {
            let Some(deadline) = deadline else {
                return channel
                    .recv()
                    .map_err(|_| io::Error::other("Git output reader stopped"))?;
            };
            loop {
                let remaining = deadline.saturating_duration_since(clock::now());
                if remaining.is_zero() {
                    return Err(timed_out());
                }
                match channel.recv_timeout(clock::poll_slice(remaining)) {
                    Ok(Err(error)) if error.kind() == io::ErrorKind::TimedOut => {
                        mark_cut_off();
                        return Err(error);
                    }
                    Ok(result) => return result,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(io::Error::other("Git output reader stopped"));
                    }
                }
            }
        }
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
        let killed = match &tree {
            Some(tree) => tree.kill(&mut child),
            None => child.kill(),
        };
        if killed.is_ok() && deadline.is_some() && error.kind() != io::ErrorKind::FileTooLarge {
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
