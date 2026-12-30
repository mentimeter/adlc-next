//! No shell: literal quoted arguments, leading environment assignments, bounded output.
use crate::PackError;
pub use crate::trace::Kind;
use adlc_ticket::program::{self, Lookup};
use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

mod group;
#[cfg(windows)]
mod job;
pub(crate) mod phases;
pub mod running;
pub mod slots;
pub use group::{
    GROUPS_DIR, TOKEN_ENV as GROUP_TOKEN_ENV, end_recorded as end_recorded_groups, process_lives,
    process_start, recording_in as recording_groups_in, stale_recorded as stale_recorded_groups,
};
pub(crate) use group::{Record as GroupRecord, spawn as spawn_group};

pub(crate) const LOG_BYTES: usize = 1024 * 1024;
/// The line that a test command's log holds between its first [`LOG_BYTES`] and its last
/// [`LOG_BYTES`], when the output was longer than both (contract §6, "The failed tests of a
/// step"). A reader of the first part stops before it.
pub const LOG_CUT_MARKER: &str =
    "[adlc-next: the output between the first 1 MiB and the last 1 MiB is not in this log]";
/// How long the output of an exited command may stay open before it counts as held by
/// another process. The command's own exit closes its output. On Unix the system tells
/// when no process holds an output, so a reader thread that the machine runs late does not
/// count. Elsewhere the time covers that reader.
pub const OUTPUT_SETTLE: Duration = Duration::from_millis(100);
/// How long ADLC reads an output that a process still holds after the command exits. Then it
/// stops that process.
const OUTPUT_DRAIN: Duration = Duration::from_millis(500);
/// The longest wait between two checks of a running command's time limit and state.
const WAIT_SLICE: Duration = Duration::from_millis(50);
pub const CARGO_TEST_WRAPPER_ENV: &str = "ADLC_NEXT_CARGO_TEST_WRAPPER";
/// Which Git config a test command sees (contract §11, "The git config of test commands").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GitConfig {
    /// The default. The test command sees no Git config of the user or of the system.
    #[default]
    Isolated,
    /// The test command sees the Git config of the user.
    User,
}

/// The Git environment of an isolated test command, shared by the head and base runs.
pub(crate) const ISOLATED_GIT_ENV: [(&str, &str); 6] = [
    ("GIT_CONFIG_NOSYSTEM", "1"),
    (
        "GIT_CONFIG_GLOBAL",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
    ),
    ("GIT_CONFIG_COUNT", "0"),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
];

thread_local! {
    /// The Git config of test commands for the current mutation or run call.
    static DEFAULT_GIT_CONFIG: std::cell::Cell<GitConfig> =
        const { std::cell::Cell::new(GitConfig::Isolated) };
}

/// Runs `f` with `config` as the default Git config of new [`Limits`].
pub(crate) fn with_default_git_config<R>(config: GitConfig, f: impl FnOnce() -> R) -> R {
    struct Reset(GitConfig);
    impl Drop for Reset {
        fn drop(&mut self) {
            DEFAULT_GIT_CONFIG.with(|slot| slot.set(self.0));
        }
    }
    let previous = DEFAULT_GIT_CONFIG.with(|slot| slot.replace(config));
    let _reset = Reset(previous);
    f()
}

fn default_git_config() -> GitConfig {
    DEFAULT_GIT_CONFIG.with(std::cell::Cell::get)
}

#[derive(Clone)]
pub struct Limits {
    pub kind: Kind,
    pub id: String,
    pub timeout: Duration,
    pub tail_bytes: usize,
    pub log: Option<PathBuf>,
    pub git_config: GitConfig,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            kind: Kind::Other,
            id: "other".into(),
            timeout: Duration::from_secs(600),
            tail_bytes: 4096,
            log: None,
            git_config: default_git_config(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal,
    TimedOut,
}
#[derive(Debug)]
pub struct Ran {
    pub exit: Exit,
    pub tail: String,
    pub took: Duration,
    /// Everything the command wrote to its standard error, from ADLC's own memory and
    /// not from the log file. `None` when that output reached [`LOG_BYTES`], so it is cut.
    pub stderr: Option<String>,
    /// Whether a process still held the command's output open [`OUTPUT_SETTLE`] after
    /// ADLC saw the command exit. Such a process can write below the command's last line.
    pub late_output: bool,
}
impl Ran {
    pub fn passed(&self) -> bool {
        self.exit == Exit::Code(0)
    }
}

fn error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Fix the command, then call done. Put shell pipelines in a repository script and call the script.",
    )
}
fn unavailable(message: impl Into<String>) -> PackError {
    let mut error = error(message).with_cause("program-unavailable");
    error.next = "Fix the command, or report the missing program in `reason` so that the owner can install it, then call done. Put shell pipelines in a repository script and call the script.".into();
    error.kind = crate::ErrorKind::ProgramUnavailable;
    error
}
fn wrapper_unavailable(message: impl Into<String>) -> PackError {
    let mut error = PackError::new(
        message,
        format!("Check {CARGO_TEST_WRAPPER_ENV} or unset it, then call done."),
    )
    .with_cause("program-unavailable");
    error.kind = crate::ErrorKind::ProgramUnavailable;
    error
}
pub(crate) fn parse(command: &str) -> Result<Vec<program::Word>, PackError> {
    let parsed =
        program::words(command).map_err(|message| error(message).with_cause("command-refused"))?;
    if parsed.iter().all(|word| word.assignment_ok) {
        return Err(
            error("The check has no program. Add a program after any NAME=value words.")
                .with_cause("command-refused"),
        );
    }
    if parsed
        .iter()
        .find(|word| !word.assignment_ok)
        .is_some_and(|word| word.text.is_empty())
    {
        return Err(unavailable(
            "The check has no program. Add a program after any NAME=value words.",
        ));
    }
    Ok(parsed)
}

/// Whether a configured command resolves to Cargo, including a path to Cargo.
pub fn is_cargo_command(command: &str) -> bool {
    let Ok(words) = program::words(command) else {
        return false;
    };
    words
        .iter()
        .find(|word| !word.assignment_ok)
        .and_then(|word| Path::new(&word.text).file_name())
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| {
            #[cfg(any(windows, target_os = "macos"))]
            {
                name.eq_ignore_ascii_case("cargo") || name.eq_ignore_ascii_case("cargo.exe")
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                name == "cargo" || name == "cargo.exe"
            }
        })
}

pub fn cargo_test_wrapper() -> Result<Option<PathBuf>, PackError> {
    let Some(value) = std::env::var_os(CARGO_TEST_WRAPPER_ENV).filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let path = PathBuf::from(&value);
    if !path.is_absolute() || value.to_str().is_none() {
        return Err(PackError::new(
            format!("{CARGO_TEST_WRAPPER_ENV} must be an absolute UTF-8 executable path."),
            format!("Set {CARGO_TEST_WRAPPER_ENV} to an absolute executable path or unset it, then call done."),
        )
        .with_cause("command-refused"));
    }
    Ok(Some(path))
}

pub fn words(command: &str) -> Vec<String> {
    program::words(command)
        .unwrap_or_default()
        .into_iter()
        .skip_while(|word| word.assignment_ok)
        .map(|word| word.text)
        .collect()
}

/// The most bytes of one stream that wait for the end of their line.
const PARTIAL_LINE_BYTES: usize = 64 * 1024;

struct Capture {
    log: Option<File>,
    written: usize,
    tail: VecDeque<u8>,
    stderr_prefix: Vec<u8>,
    limit: usize,
    /// The bytes of the standard output and of the standard error that wait for the end
    /// of their line. The log and the tail get whole lines, so that the bytes of one
    /// stream never stand inside a line of the other.
    partial: [Vec<u8>; 2],
    /// The stream whose last pushed bytes did not end their line. A push of the other
    /// stream ends that line first.
    open: Option<usize>,
    /// When the runner printed the first line that starts its tests.
    first_test: Option<Instant>,
    /// What the run watches for in its standard output, and what it saw.
    watch: Option<Watch>,
    watched: Watched,
    /// How far a Cargo test command got, read from both streams, when the caller asks.
    progress: Option<crate::test_targets::CargoProgress>,
    /// For a test command: the last [`LOG_BYTES`] of the output after the first
    /// [`LOG_BYTES`], which the log gets after [`LOG_CUT_MARKER`] when the command ends.
    log_end: Option<VecDeque<u8>>,
    /// The file that gets every byte of the standard output, for a runner that has no
    /// results file option (see [`copy_stdout_to`]).
    stdout_copy: Option<File>,
}
impl Capture {
    /// Writes the kept end of a long test output after the marker line.
    fn end_log(&mut self) -> std::io::Result<()> {
        let Some(end) = self.log_end.take().filter(|end| !end.is_empty()) else {
            return Ok(());
        };
        if let Some(file) = &mut self.log {
            let (first, second) = end.as_slices();
            file.write_all(format!("\n{LOG_CUT_MARKER}\n").as_bytes())?;
            file.write_all(first)?;
            file.write_all(second)?;
        }
        Ok(())
    }
    /// Take in bytes of one stream. Push its whole lines, and a part without a line end
    /// once it passes [`PARTIAL_LINE_BYTES`].
    fn take(&mut self, stream: usize, bytes: &[u8]) -> std::io::Result<()> {
        self.partial[stream].extend_from_slice(bytes);
        let pending = &self.partial[stream];
        let end = match pending.iter().rposition(|byte| *byte == b'\n') {
            Some(at) => at + 1,
            None if pending.len() >= PARTIAL_LINE_BYTES => pending.len(),
            None => return Ok(()),
        };
        let lines: Vec<u8> = self.partial[stream].drain(..end).collect();
        if stream == 0
            && let Some(file) = &mut self.stdout_copy
        {
            file.write_all(&lines)?;
        }
        if self.first_test.is_none()
            && String::from_utf8_lossy(&lines)
                .split('\n')
                .any(phases::starts_tests)
        {
            self.first_test = Some(adlc_base::clock::now());
        }
        if let Some(progress) = &mut self.progress {
            for line in String::from_utf8_lossy(&lines).split('\n') {
                progress.line(line);
            }
        }
        if stream == 0
            && let Some(watch) = &self.watch
        {
            let text = String::from_utf8_lossy(&lines);
            for line in text.split('\n') {
                let line = line.strip_suffix('\r').unwrap_or(line);
                match watch {
                    Watch::Collect(at) => {
                        if at.failed_name(line).is_some() {
                            self.watched.failed = true;
                        } else if let Some(name) = at.passed_name(line) {
                            if self.watched.passed.len() >= WATCHED_NAMES {
                                // Too many names to keep: never stop on this command.
                                self.watched.failed = true;
                            } else {
                                self.watched.passed.insert(name.to_owned());
                            }
                        }
                    }
                    Watch::Stop(at, passed) => {
                        if self.watched.stopped.is_none()
                            && at
                                .failed_name(line)
                                .is_some_and(|name| passed.contains(name))
                        {
                            self.watched.stopped = Some(line.to_owned());
                        } else if let Some(name) = at.passed_name(line)
                            && self.watched.passed.len() < WATCHED_NAMES
                        {
                            // The caller can check that each test it named did run.
                            self.watched.passed.insert(name.to_owned());
                        }
                    }
                }
            }
        }
        self.push(stream, &lines)
    }
    /// Push the bytes of one stream that still wait for the end of their line.
    fn flush(&mut self, stream: usize) -> std::io::Result<()> {
        let rest = std::mem::take(&mut self.partial[stream]);
        if rest.is_empty() {
            return Ok(());
        }
        if stream == 0
            && let Some(file) = &mut self.stdout_copy
        {
            file.write_all(&rest)?;
        }
        self.push(stream, &rest)
    }
    fn push(&mut self, stream: usize, bytes: &[u8]) -> std::io::Result<()> {
        if self.open.is_some_and(|open| open != stream) {
            self.append(b"\n")?;
        }
        self.open = (!bytes.ends_with(b"\n")).then_some(stream);
        self.append(bytes)
    }
    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let count = bytes.len().min(LOG_BYTES.saturating_sub(self.written));
        if let Some(file) = &mut self.log {
            file.write_all(&bytes[..count])?;
        }
        self.written += count;
        if let Some(end) = &mut self.log_end {
            let rest = &bytes[count..];
            let keep = &rest[rest.len().saturating_sub(LOG_BYTES)..];
            let discard = (end.len() + keep.len()).saturating_sub(LOG_BYTES);
            end.drain(..discard);
            end.extend(keep);
        }
        if bytes.len() >= self.limit {
            self.tail.clear();
            self.tail.extend(&bytes[bytes.len() - self.limit..]);
        } else {
            let discard = (self.tail.len() + bytes.len()).saturating_sub(self.limit);
            self.tail.drain(..discard);
            self.tail.extend(bytes);
        }
        Ok(())
    }
}
/// Reads one output of a command into `capture`. The end of the thread drops `wake`, so the
/// thread that waits for the command wakes when the output ends: a command's exit ends it.
fn reader(
    mut stream: impl Read + Send + 'static,
    capture: Arc<Mutex<Capture>>,
    stderr: bool,
    wake: mpsc::Sender<()>,
) -> thread::JoinHandle<std::io::Result<()>> {
    thread::spawn(adlc_base::clock::carried(move || {
        let _wake = wake;
        let mut buffer = [0; 8192];
        let index = usize::from(stderr);
        loop {
            let read = stream.read(&mut buffer);
            let mut capture = capture
                .lock()
                .map_err(|_| std::io::Error::other("Output reader lock failed"))?;
            let count = match read {
                Ok(0) => return capture.flush(index),
                Ok(count) => count,
                Err(error) => {
                    capture.flush(index)?;
                    return Err(error);
                }
            };
            if stderr && capture.stderr_prefix.len() < LOG_BYTES {
                let remaining = LOG_BYTES - capture.stderr_prefix.len();
                capture
                    .stderr_prefix
                    .extend_from_slice(&buffer[..count.min(remaining)]);
            }
            capture.take(index, &buffer[..count])?;
        }
    }))
}
/// A watch on the read end of a command's output pipe. It tells whether every process
/// closed its write end, whatever the reader thread has read so far. It shares the reader's
/// own descriptor, so the pipe closes when the reader ends, as without the watch.
struct OutputEnd {
    #[cfg(unix)]
    pipe: std::sync::Weak<File>,
}

/// Without `poll`, an output ends only with its reader, and the job of the command tells
/// whether a process still holds it.
#[cfg(not(unix))]
impl OutputEnd {
    /// The output for its reader thread, and its watch.
    fn share<P: Read + Send + 'static>(output: P) -> (P, Self) {
        (output, Self {})
    }

    fn closed(&self) -> bool {
        false
    }
}

/// The read end of an output pipe that the reader thread shares with an [`OutputEnd`].
#[cfg(unix)]
struct SharedOutput(Arc<File>);

#[cfg(unix)]
impl Read for SharedOutput {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        (&*self.0).read(buf)
    }
}

#[cfg(unix)]
impl OutputEnd {
    /// The output for its reader thread, and its watch.
    fn share(output: impl Into<std::os::fd::OwnedFd>) -> (SharedOutput, Self) {
        let file = Arc::new(File::from(output.into()));
        let pipe = Arc::downgrade(&file);
        (SharedOutput(file), Self { pipe })
    }

    /// Whether no process holds the write end of the output any more. The system reports
    /// it while the pipe still holds output that the reader has not read. After the reader
    /// ends, the pipe is gone and the reader's end answers instead.
    #[allow(unsafe_code)]
    fn closed(&self) -> bool {
        use std::ffi::{c_int, c_short};
        use std::os::fd::AsRawFd;
        #[repr(C)]
        struct PollFd {
            fd: c_int,
            events: c_short,
            revents: c_short,
        }
        // `nfds_t`: `unsigned long` in glibc, musl and illumos, `unsigned int` in Bionic
        // and the BSDs.
        #[cfg(any(target_os = "linux", target_os = "illumos", target_os = "solaris"))]
        type Count = std::ffi::c_ulong;
        #[cfg(not(any(target_os = "linux", target_os = "illumos", target_os = "solaris")))]
        type Count = std::ffi::c_uint;
        // The same values on every supported Unix. macOS reports a hang-up only on a
        // descriptor that asks for input events.
        const POLLIN: c_short = 0x1;
        const POLLHUP: c_short = 0x10;
        // OS boundary: the standard library has no call that tells whether a pipe still
        // has a writer without reading from it.
        unsafe extern "C" {
            fn poll(fds: *mut PollFd, count: Count, timeout: c_int) -> c_int;
        }
        let Some(pipe) = self.pipe.upgrade() else {
            return false;
        };
        let mut entry = PollFd {
            fd: pipe.as_raw_fd(),
            events: POLLIN,
            revents: 0,
        };
        // SAFETY: `entry` is one valid `pollfd` for the duration of the call, and `pipe`
        // keeps its descriptor open. A zero timeout returns at once.
        let ready = unsafe { poll(&mut entry, 1, 0) };
        ready == 1 && entry.revents & POLLHUP != 0
    }
}

pub(crate) fn kill(child: &mut Child) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let status = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if status.success() {
            return Ok(());
        }
    }
    #[cfg(unix)]
    {
        // CommandExt starts a fresh group; kill cargo and its children together.
        // Without `--`, procps-ng 4.0.4 reads the negative group id as an option and
        // exits 0 without sending a signal.
        let status = Command::new("/bin/kill")
            .args(["-s", "KILL", "--", &format!("-{}", child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if status.success() {
            return Ok(());
        }
    }
    child.kill()
}

pub fn run(top: &Path, command: &str, limits: &Limits) -> Result<Ran, PackError> {
    run_command(top, command, None, limits)
}

/// Run a command with caller-owned environment variables, which override the command's own
/// leading assignments.
pub fn run_with_env(
    top: &Path,
    command: &str,
    limits: &Limits,
    env: &[(&str, &std::ffi::OsStr)],
) -> Result<Ran, PackError> {
    run_with_env_inner(top, command, None, limits, env, &[], false).map(|(ran, _)| ran)
}

/// Run a configured test command, using the optional Cargo wrapper.
pub fn run_test(top: &Path, command: &str, limits: &Limits) -> Result<Ran, PackError> {
    run_test_with_env(top, command, limits, &[], &[]).map(|(ran, _)| ran)
}

/// The most names of passed tests that one watched run keeps.
const WATCHED_NAMES: usize = 200_000;

/// What a test run watches for in its own standard output.
#[derive(Debug, Clone)]
pub(crate) enum Watch {
    /// Keep the names of passed tests and note any failed-test line. Never stops the run.
    Collect(crate::manifest::StopAt),
    /// Stop at the first failed-test line that names one of these tests. Keep the names of
    /// passed tests, up to the same bound as `Collect`.
    Stop(
        crate::manifest::StopAt,
        std::sync::Arc<std::collections::BTreeSet<String>>,
    ),
}

/// What a watched test run saw on its standard output.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Watched {
    /// The failed-test line that stopped the run.
    pub stopped: Option<String>,
    /// A failed-test line appeared, or too many names did.
    pub failed: bool,
    /// The names of the tests that passed.
    pub passed: std::collections::BTreeSet<String>,
    /// The part of a chain that printed the line in `stopped`. A test runs alone with the
    /// words of its own part.
    pub stopped_in: Option<String>,
    /// The part of a chain that did not pass, where the chain stopped.
    pub failed_in: Option<String>,
}

impl Watched {
    /// Adds what a later run of the same watch saw, such as the next part of a chain. The
    /// first stop stays, and the names keep their bound.
    fn add(&mut self, later: Watched) {
        if self.stopped.is_none() {
            self.stopped = later.stopped;
        }
        self.failed |= later.failed;
        for name in later.passed {
            if self.passed.len() >= WATCHED_NAMES {
                self.failed = true;
                break;
            }
            self.passed.insert(name);
        }
    }
}

thread_local! {
    static WATCH: std::cell::RefCell<Option<Watch>> = const { std::cell::RefCell::new(None) };
    static WATCHED: std::cell::RefCell<Watched> = std::cell::RefCell::new(Watched::default());
    static PROGRESS: std::cell::RefCell<Option<crate::test_targets::CargoProgress>> =
        const { std::cell::RefCell::new(None) };
    static STDOUT_COPY: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Ends the copy of the standard output that [`copy_stdout_to`] started.
pub(crate) struct StdoutCopy;

impl Drop for StdoutCopy {
    fn drop(&mut self) {
        STDOUT_COPY.with(|cell| *cell.borrow_mut() = None);
    }
}

/// Until the returned guard drops, each command that this thread runs also writes its whole
/// standard output to the new file `path`. `go test -json` has no option for a results file.
pub(crate) fn copy_stdout_to(path: &Path) -> StdoutCopy {
    STDOUT_COPY.with(|cell| *cell.borrow_mut() = Some(path.to_path_buf()));
    StdoutCopy
}

/// Run a configured test command, as in [`run_test`], and read how far it got from its
/// whole output, not only from the log, which keeps the first [`LOG_BYTES`].
pub fn run_test_with_progress(
    top: &Path,
    command: &str,
    limits: &Limits,
) -> Result<(Ran, crate::test_targets::CargoProgress), PackError> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PROGRESS.with(|cell| *cell.borrow_mut() = None);
        }
    }
    let _reset = Reset;
    PROGRESS.with(|cell| *cell.borrow_mut() = Some(Default::default()));
    let ran = run_test(top, command, limits)?;
    let progress = PROGRESS.with(|cell| cell.borrow_mut().take().unwrap_or_default());
    Ok((ran, progress))
}

/// Run a configured test command, as in [`run_test`], that watches its standard output.
/// A [`Watch::Stop`] run ends at the first failed-test line that names a listed test.
pub(crate) fn run_test_watched(
    top: &Path,
    command: &str,
    limits: &Limits,
    watch: Option<Watch>,
) -> Result<(Ran, Watched), PackError> {
    run_test_watched_with_env(top, command, limits, watch, &[])
}

/// As [`run_test_watched`], with caller-owned environment variables.
pub(crate) fn run_test_watched_with_env(
    top: &Path,
    command: &str,
    limits: &Limits,
    watch: Option<Watch>,
    env: &[(&str, &std::ffi::OsStr)],
) -> Result<(Ran, Watched), PackError> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            WATCH.with(|cell| *cell.borrow_mut() = None);
            WATCHED.with(|cell| *cell.borrow_mut() = Watched::default());
        }
    }
    let _reset = Reset;
    WATCHED.with(|cell| *cell.borrow_mut() = Watched::default());
    WATCH.with(|cell| *cell.borrow_mut() = watch);
    let (ran, _) = run_test_with_env(top, command, limits, env, &[])?;
    Ok((
        ran,
        WATCHED.with(|cell| std::mem::take(&mut *cell.borrow_mut())),
    ))
}

/// The test commands that ADLC joined into one selection, by the text that names them.
/// Only ADLC adds an entry, after it checked each command, so no configured or agent
/// text can name a chain that ADLC did not build.
static CHAINS: std::sync::Mutex<Vec<(String, Vec<String>)>> = std::sync::Mutex::new(Vec::new());

/// The separator in the text of a chain. A checked selection command has no shell words, so
/// it never holds this separator unquoted.
pub(crate) const CHAIN_SEPARATOR: &str = " && ";

/// Name several checked test commands as one test command, which runs them in order and
/// stops at the first one that does not pass (contract §11.1, "One selection per tree").
/// One command names itself.
pub(crate) fn chain(commands: &[String]) -> String {
    if let [one] = commands {
        return one.clone();
    }
    let text = commands.join(CHAIN_SEPARATOR);
    let mut chains = CHAINS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !chains.iter().any(|(known, _)| *known == text) {
        chains.push((text.clone(), commands.to_vec()));
    }
    text
}

/// The commands of a chain that [`chain`] built, or `None` for any other text.
pub(crate) fn chain_parts(command: &str) -> Option<Vec<String>> {
    CHAINS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(known, _)| known == command)
        .map(|(_, parts)| parts.clone())
}

/// Run a configured test command with caller-owned environment and isolation settings.
/// A chain runs its commands in order with the time that is left, and gives the result of
/// the first one that does not pass, or of the last one.
pub(crate) fn run_test_with_env(
    top: &Path,
    command: &str,
    limits: &Limits,
    env: &[(&str, &std::ffi::OsStr)],
    remove_env: &[&str],
) -> Result<(Ran, Option<String>), PackError> {
    // The caller's pairs come after the isolation pair, so a caller value wins.
    let mut effective: Vec<(&str, &std::ffi::OsStr)> = Vec::new();
    if limits.git_config == GitConfig::Isolated {
        for (key, value) in ISOLATED_GIT_ENV {
            effective.push((key, std::ffi::OsStr::new(value)));
        }
    }
    effective.extend(env.iter().copied());
    if crate::nextest::is_nextest_run(command)
        || chain_parts(command).is_some_and(|parts| {
            parts
                .iter()
                .any(|part| crate::nextest::is_nextest_run(part))
        })
    {
        for (name, value) in crate::nextest::ENV {
            effective.push((name, std::ffi::OsStr::new(value)));
        }
    }
    let env: &[(&str, &std::ffi::OsStr)] = &effective;
    let Some(parts) = chain_parts(command) else {
        return run_with_env_inner(top, command, None, limits, env, remove_env, true);
    };
    // The chain keeps one heavy-check slot for all its commands, and its time starts after it.
    let _slot = slots::take(limits.kind, |total| {
        running::waiting(command, limits, total)
    });
    let started = adlc_base::clock::now();
    let mut last = None;
    for part in parts {
        let mut part_limits = limits.clone();
        part_limits.timeout = limits
            .timeout
            .saturating_sub(adlc_base::clock::since(started));
        // A part that cannot start leaves no waiting entry of the chain behind.
        let (mut ran, extra) =
            run_with_env_inner(top, &part, None, &part_limits, env, remove_env, true)
                .inspect_err(|_| running::not_started())?;
        ran.took = adlc_base::clock::since(started);
        WATCHED.with(|cell| {
            let mut watched = cell.borrow_mut();
            if watched.stopped.is_some() && watched.stopped_in.is_none() {
                watched.stopped_in = Some(part.clone());
            }
            if !ran.passed() {
                watched.failed_in = Some(part.clone());
            }
        });
        let passed = ran.passed();
        last = Some((ran, extra));
        if !passed {
            break;
        }
    }
    Ok(last.expect("a chain has at least two commands"))
}

/// Expand standalone file placeholders only after splitting the command. Paths
/// are literal arguments, never reparsed as command text or shell syntax.
pub fn run_args(
    top: &Path,
    command: &str,
    files: &[String],
    limits: &Limits,
) -> Result<Ran, PackError> {
    run_command(top, command, Some(files), limits)
}

fn run_command(
    top: &Path,
    command: &str,
    files: Option<&[String]>,
    limits: &Limits,
) -> Result<Ran, PackError> {
    run_with_env_inner(top, command, files, limits, &[], &[], false).map(|(ran, _)| ran)
}

fn run_with_env_inner(
    top: &Path,
    command: &str,
    files: Option<&[String]>,
    limits: &Limits,
    env: &[(&str, &std::ffi::OsStr)],
    remove_env: &[&str],
    wrap_cargo: bool,
) -> Result<(Ran, Option<String>), PackError> {
    let mut started = false;
    let result = execute(
        top,
        command,
        files,
        limits,
        ProcessEnv {
            set: env,
            remove: remove_env,
        },
        wrap_cargo,
        &mut started,
    );
    if let Err(error) = &result {
        if let Some(cause) = error.cause {
            crate::trace::cause(cause);
        }
        if !started {
            crate::trace::command(limits, Duration::ZERO, None);
        }
    }
    result
}

#[cfg(all(test, windows))]
mod process_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_process_that_holds_the_output_is_counted_and_stopped() {
        let top = adlc_conformance::fixture::Scratch::temp("held-output");
        let limits = Limits {
            timeout: Duration::from_secs(60),
            ..Limits::default()
        };
        // `start /b` leaves `ping` running with the command's output after `cmd` exits.
        let started = adlc_base::clock::now();
        let error = run(&top, "cmd /d /c start /b ping -n 30 127.0.0.1", &limits).unwrap_err();
        assert!(
            error
                .message
                .contains("holding its output (1 of its processes still ran)"),
            "{error:?}"
        );
        assert!(
            adlc_base::clock::since(started) < Duration::from_secs(20),
            "{:?}",
            adlc_base::clock::since(started)
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_command_that_ends_with_its_descendants_is_not_refused() {
        let top = adlc_conformance::fixture::Scratch::temp("ended-output");
        let ran = run(&top, "cmd /d /c ping -n 2 127.0.0.1", &Limits::default()).unwrap();
        assert_eq!(ran.exit, Exit::Code(0));
    }

    /// A package manager puts an extensionless Unix script next to its `.cmd` shim. The
    /// runner starts the shim, and each argument stays one word through `cmd.exe`.
    #[cfg(windows)]
    #[test]
    fn a_cmd_shim_starts_with_its_arguments_kept_whole() {
        let top = adlc_conformance::fixture::Scratch::temp("cmd-shim");
        std::fs::write(top.join("tool"), "#!/bin/sh\necho synthetic\n").unwrap();
        std::fs::write(top.join("tool.cmd"), "@echo off\r\necho(%*\r\n").unwrap();
        let ran = run(
            &top,
            "./tool run 'two words' 'x & echo injected> pwned.txt' plain",
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(ran.exit, Exit::Code(0), "{}", ran.tail);
        assert!(ran.tail.contains("two words"), "{}", ran.tail);
        assert!(
            ran.tail.contains("x & echo injected> pwned.txt"),
            "{}",
            ran.tail
        );
        assert!(ran.tail.contains("plain"), "{}", ran.tail);
        assert!(
            !top.join("pwned.txt").exists(),
            "an argument ran as a command"
        );
    }
}

struct ProcessEnv<'a, 'b> {
    set: &'a [(&'b str, &'b std::ffi::OsStr)],
    remove: &'a [&'b str],
}

/// The folders of `files` as `./<folder>` words, `.` for the repository root, each one once.
/// A tool that takes packages, such as `go vet`, reads these where a tool for files reads `{files}`.
pub(crate) fn packages_of(files: &[String]) -> Vec<String> {
    let folders: std::collections::BTreeSet<String> = files
        .iter()
        .map(|file| match file.rsplit_once('/') {
            Some((folder, _)) if !folder.is_empty() => {
                format!("./{}", folder.trim_start_matches("./"))
            }
            _ => ".".to_owned(),
        })
        .collect();
    folders.into_iter().collect()
}

fn execute(
    top: &Path,
    command: &str,
    files: Option<&[String]>,
    limits: &Limits,
    env: ProcessEnv<'_, '_>,
    wrap_cargo: bool,
    did_start: &mut bool,
) -> Result<(Ran, Option<String>), PackError> {
    let parsed = parse(command)?;
    let found = Lookup::from_env(top)
        .resolve(command)
        .map_err(unavailable)?;
    let program = found.program;
    let wrapper = if wrap_cargo && is_cargo_command(command) {
        cargo_test_wrapper()?
    } else {
        None
    };
    let wrapped = wrapper.is_some();
    let mut words = parsed.into_iter().peekable();
    let mut child = if let Some(wrapper) = wrapper {
        let mut child = Command::new(wrapper);
        child.arg(&program);
        child
    } else {
        Command::new(program)
    };
    // A program that only the login shell's `PATH` holds runs with that `PATH` too, so the
    // programs that it starts are found the same way (contract §4, "Programs of checks").
    if let Some(path) = found.path {
        child.env("PATH", path);
    }
    while let Some(word) = words.peek().filter(|word| word.assignment_ok) {
        let (name, value) = word.text.split_once('=').expect("assignment has =");
        child.env(name, value);
        words.next();
    }
    words.next(); // The resolved program, not an argument.
    // A mutant run gets the `mutation.env` of the built-in packs, such as a setting that
    // keeps Python from writing the mutant's bytecode (contract §11.1, "Mutation").
    if limits.kind == Kind::Mutant {
        child.envs(crate::manifest::mutant_env());
    }
    // Caller-owned isolation settings override leading command assignments.
    child.envs(env.set.iter().copied());
    for name in env.remove {
        child.env_remove(name);
    }
    if wrap_cargo {
        child.env_remove(CARGO_TEST_WRAPPER_ENV);
    }
    for word in words {
        if word.unquoted
            && word.text == "{files}"
            && let Some(files) = files
        {
            child.args(files);
            continue;
        }
        if word.unquoted
            && word.text == "{packages}"
            && let Some(files) = files
        {
            child.args(packages_of(files));
            continue;
        }
        child.arg(word.text);
    }
    child
        .current_dir(top)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    let log = limits
        .log
        .as_ref()
        .map(|path| {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            File::create(path)
        })
        .transpose()
        .map_err(|e| {
            error(format!(
                "Cannot create command log: {e}. Check the run folder's permissions."
            ))
        })?;
    let capture = Arc::new(Mutex::new(Capture {
        log,
        written: 0,
        tail: VecDeque::new(),
        stderr_prefix: Vec::new(),
        limit: limits.tail_bytes,
        partial: [Vec::new(), Vec::new()],
        open: None,
        first_test: None,
        watch: WATCH.with(|watch| watch.borrow().clone()),
        watched: Watched::default(),
        progress: PROGRESS.with(|progress| progress.borrow().clone()),
        log_end: (limits.kind == crate::trace::Kind::Test).then(VecDeque::new),
        stdout_copy: STDOUT_COPY
            .with(|cell| cell.borrow().clone())
            .map(|path| {
                // `create_new`: ADLC refuses a results file that exists before the command.
                File::options()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map_err(|e| {
                        error(format!(
                            "Cannot create the results file `{}`: {e}. Make the system temporary folder writable.",
                            path.display()
                        ))
                    })
            })
            .transpose()?,
    }));
    // A heavy command waits for a slot (contract §7.2, "Heavy checks: slots"). Its time and
    // its time limit start after the wait.
    let _slot = slots::take(limits.kind, |total| {
        running::waiting(command, limits, total)
    });
    // The wait for this slot, or for the slot of the chain that runs this command.
    let waited = slots::claim_wait();
    if slots::holding() {
        child.env(slots::HELD_ENV, "1");
    }
    // Step setup can read certificate objects after the engine's boundary.
    // Reap those readers before the person's program starts.
    adlc_evidence::reset_request_reads();
    let started = adlc_base::clock::now();
    // A fresh process group, so a kill reaches cargo and its children together.
    let (mut child, _group) = spawn_group(&mut child).map_err(|e| {
        // A command that waited for a slot wrote a waiting entry. It does not run now.
        running::not_started();
        let message = if wrapped {
            format!("Cannot start the Cargo test wrapper: {e}.")
        } else {
            format!("Cannot start `{command}`: {e}.")
        };
        if wrapped {
            wrapper_unavailable(message)
        } else {
            unavailable(message)
        }
    })?;
    *did_start = true;
    // Best effort: without a job, an output that stays open is refused as before.
    #[cfg(windows)]
    let job = job::Job::hold(&child).ok();
    struct Record<'a> {
        command: &'a str,
        limits: &'a Limits,
        started: Instant,
        exit: Exit,
        took: Option<Duration>,
        build: Option<Duration>,
        running: Option<running::Entry>,
    }
    impl Drop for Record<'_> {
        fn drop(&mut self) {
            if let Some(running) = self.running.take() {
                running.end(self.exit, self.took, self.build);
            }
            let took = self
                .took
                .unwrap_or_else(|| adlc_base::clock::since(self.started));
            crate::trace::command_ran(self.limits, self.command, took, self.exit, self.build);
            crate::trace::failed_run(self.command, self.limits, took, self.exit);
        }
    }
    let mut record = Record {
        command,
        limits,
        started,
        exit: Exit::Signal,
        took: None,
        build: None,
        running: Some(running::begin(command, limits, waited)),
    };
    let (wake, woken) = mpsc::channel::<()>();
    // A watch on each output, so ADLC can ask the system whether a process still
    // holds it, apart from the progress of the reader threads.
    let (stdout_pipe, stdout_end) = OutputEnd::share(child.stdout.take().expect("piped stdout"));
    let (stderr_pipe, stderr_end) = OutputEnd::share(child.stderr.take().expect("piped stderr"));
    let outputs = [stdout_end, stderr_end];
    let stdout = reader(stdout_pipe, capture.clone(), false, wake.clone());
    let stderr = reader(stderr_pipe, capture.clone(), true, wake);
    // After both outputs end, the command is about to exit, or a process that it left keeps
    // running without output: check again soon, then less often.
    let mut after_output = Duration::from_micros(100);
    let mut timer = started;
    let exit = loop {
        hold_timer_until_start_marker(&mut timer);
        let status = match child.try_wait() {
            Ok(status) => status,
            Err(e) => {
                let _ = kill(&mut child);
                let _ = child.wait();
                return Err(error(format!("Cannot wait for `{command}`: {e}.")));
            }
        };
        if let Some(status) = status {
            break status.code().map_or(Exit::Signal, Exit::Code);
        }
        if capture
            .lock()
            .is_ok_and(|capture| capture.watched.stopped.is_some())
        {
            kill(&mut child).map_err(|e| {
                error(format!(
                    "Cannot stop `{command}` after its first failed test: {e}. Stop its process group and retry."
                ))
            })?;
            child
                .wait()
                .map_err(|e| error(format!("Cannot reap `{command}`: {e}.")))?;
            break Exit::Signal;
        }
        if adlc_base::clock::since(timer) >= limits.timeout {
            kill(&mut child).map_err(|e| {
                error(format!(
                    "Cannot stop timed-out `{command}`: {e}. Stop its process group and retry."
                ))
            })?;
            child
                .wait()
                .map_err(|e| error(format!("Cannot reap `{command}`: {e}.")))?;
            break Exit::TimedOut;
        }
        // Wait until both outputs end, at most until the next check of the time limit and of
        // a failed test. A failed test stops the command at that check, as a check without
        // output events would: a kill right after the line can reach the command while it
        // starts a child.
        let pause = WAIT_SLICE.min(
            limits
                .timeout
                .saturating_sub(adlc_base::clock::since(timer)),
        );
        let slice = adlc_base::clock::poll_slice(pause);
        match woken.recv_timeout(slice) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let real = adlc_base::clock::poll_slice(after_output.min(pause));
                thread::sleep(real);
                after_output = (after_output * 2).min(WAIT_SLICE);
            }
        }
    };
    record.exit = exit;
    // A descendant can leave the process group and keep a pipe open even after
    // kill. Drain for a bounded grace period on both normal exit and timeout;
    // unfinished readers are detached, never joined without a deadline.
    let exited = adlc_base::clock::now();
    #[cfg(test)]
    settle(Settle::Exited);
    // An output has ended when its reader is done, or when no process holds it any more.
    // The reader of a closed output reaches the end of it, however late the machine runs
    // that reader.
    let ended = |handle: &thread::JoinHandle<_>, output: &OutputEnd| {
        handle.is_finished() || output.closed()
    };
    let all_ended = || ended(&stdout, &outputs[0]) && ended(&stderr, &outputs[1]);
    while !all_ended() && adlc_base::clock::since(exited) < OUTPUT_SETTLE {
        thread::sleep(Duration::from_millis(1));
    }
    // The exit of the command closed its own output. Output that is still open now is
    // held by a process that the command left behind.
    let late_output = !all_ended();
    #[cfg(test)]
    settle(Settle::Decided);
    // A closed output ends its reader soon, so the wait for it lasts up to the command's
    // own time limit. An output that a process still holds gets a short drain.
    let drain_deadline = exited + OUTPUT_DRAIN;
    let closed_deadline = (timer + limits.timeout).max(drain_deadline);
    while !(stdout.is_finished() && stderr.is_finished())
        && adlc_base::clock::now()
            < if all_ended() {
                closed_deadline
            } else {
                drain_deadline
            }
    {
        thread::sleep(Duration::from_millis(10));
    }
    let stopped = capture
        .lock()
        .map_err(|_| error("Cannot read captured output. Retry the command."))?
        .watched
        .stopped
        .is_some();
    // On Windows the job tells whether a process still holds the output. With none
    // left, the output closes once the machine runs the readers, so wait for them
    // until the command's own time limit.
    #[cfg(windows)]
    let holders = job.as_ref().map(|job| {
        let deadline = timer + limits.timeout;
        loop {
            let active = job.active_processes();
            if (stdout.is_finished() && stderr.is_finished())
                || !matches!(active, Ok(0))
                || adlc_base::clock::now() >= deadline
            {
                break active;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
    if !(stdout.is_finished() && stderr.is_finished()) {
        let _ = kill(&mut child);
        #[cfg(windows)]
        if let Some(job) = &job {
            let _ = job.terminate();
        }
        if exit != Exit::TimedOut && !stopped {
            #[cfg(windows)]
            let still = match holders {
                Some(Ok(count)) => format!(" ({count} of its processes still ran)"),
                _ => String::new(),
            };
            #[cfg(not(windows))]
            let still = "";
            return Err(error(format!(
                "`{command}` exited but left a process holding its output{still}; it was stopped."
            )));
        }
    }
    for handle in [stdout, stderr] {
        if handle.is_finished() {
            handle
                .join()
                .map_err(|_| error("Command output reader stopped. Check the run log and retry."))?
                .map_err(|e| error(format!("Cannot capture command output: {e}.")))?;
        }
    }
    let mut capture = capture
        .lock()
        .map_err(|_| error("Cannot read captured output. Retry the command."))?;
    // A reader that is still open holds the start of a line. Keep it in the output.
    for stream in 0..2 {
        capture
            .flush(stream)
            .map_err(|e| error(format!("Cannot capture command output: {e}.")))?;
    }
    capture
        .end_log()
        .map_err(|e| error(format!("Cannot capture command output: {e}.")))?;
    let bytes: Vec<_> = capture.tail.iter().copied().collect();
    // Lossy decoding can expand a partial character; still honor the byte cap.
    let mut tail = String::from_utf8_lossy(&bytes).into_owned();
    while tail.len() > limits.tail_bytes {
        tail.drain(..tail.chars().next().unwrap().len_utf8());
    }
    let stderr = String::from_utf8_lossy(&capture.stderr_prefix);
    let first_stderr_line = stderr
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n') || capture.stderr_prefix.len() < LOG_BYTES)
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned);
    let whole_stderr = (capture.stderr_prefix.len() < LOG_BYTES).then(|| stderr.into_owned());
    let took = adlc_base::clock::since(started);
    record.took = Some(took);
    if let Some(at) = capture.first_test {
        let build = at.saturating_duration_since(started);
        phases::add(build);
        if matches!(limits.kind, Kind::Test | Kind::Baseline) {
            record.build = Some(build);
        }
    }
    // The parts of a chain run one after the other under one watch, so their names add up.
    WATCHED.with(|cell| cell.borrow_mut().add(std::mem::take(&mut capture.watched)));
    if let Some(progress) = capture.progress.take() {
        PROGRESS.with(|cell| *cell.borrow_mut() = Some(progress));
    }
    Ok((
        Ran {
            exit,
            tail,
            took,
            stderr: whole_stderr,
            late_output,
        },
        first_stderr_line,
    ))
}

/// Read a file that ADLC wrote in the run folder. A link or another kind of file at the
/// path is an error, so ADLC never reads a file that a link names.
pub(crate) fn read_regular(path: &Path) -> std::io::Result<Vec<u8>> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(std::io::Error::other("Expected a regular file"));
    }
    std::fs::read(path)
}

#[cfg(test)]
thread_local! {
    static START_MARKER: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Tests count a command's timeout from when the command writes `marker`, so a slow
/// process start on a loaded machine cannot spend it. `None` restores the real timer.
#[cfg(test)]
pub(crate) fn set_timeout_from_start_marker(marker: Option<PathBuf>) {
    START_MARKER.with(|hook| *hook.borrow_mut() = marker);
}

/// The moments after a command exits at which a test acts.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Settle {
    /// ADLC read the time of the exit.
    Exited,
    /// ADLC decided whether a process held the output late.
    Decided,
}

#[cfg(test)]
type SettleHook = Box<dyn FnMut(Settle)>;

#[cfg(test)]
thread_local! {
    static SETTLE_HOOK: std::cell::RefCell<Option<SettleHook>> = const { std::cell::RefCell::new(None) };
}

/// Runs `hook` at each [`Settle`] moment of the commands that this thread runs, so a test can
/// move a manual clock or release a fixture process at that moment. `None` removes it.
#[cfg(test)]
pub(crate) fn on_settle(hook: Option<SettleHook>) {
    SETTLE_HOOK.with(|cell| *cell.borrow_mut() = hook);
}

#[cfg(test)]
fn settle(moment: Settle) {
    SETTLE_HOOK.with(|cell| {
        if let Some(hook) = cell.borrow_mut().as_mut() {
            hook(moment);
        }
    });
}

fn hold_timer_until_start_marker(timer: &mut Instant) {
    #[cfg(test)]
    if START_MARKER.with(|hook| hook.borrow().as_ref().is_some_and(|m| !m.exists())) {
        *timer = adlc_base::clock::now();
    }
    #[cfg(not(test))]
    let _ = timer;
}

#[cfg(test)]
mod cargo_program_tests {
    use super::is_cargo_command;

    #[test]
    fn recognizes_cargo_program_names() {
        assert!(is_cargo_command("cargo test"));
        assert!(is_cargo_command("/toolchain/bin/cargo.exe test"));
        #[cfg(any(windows, target_os = "macos"))]
        assert!(is_cargo_command("CARGO test"));
        #[cfg(not(any(windows, target_os = "macos")))]
        assert!(!is_cargo_command("CARGO test"));
    }
}

#[cfg(test)]
mod capture_tests {
    use super::*;

    #[test]
    fn a_stream_that_ends_mid_line_never_joins_a_line_of_the_other_stream() {
        // The order of the flaky run: the standard output closes on a part without a line
        // end before the standard error finishes its line.
        let mut capture = Capture {
            log: None,
            written: 0,
            tail: VecDeque::new(),
            stderr_prefix: Vec::new(),
            limit: 1024,
            partial: [Vec::new(), Vec::new()],
            open: None,
            first_test: None,
            watch: None,
            watched: Watched::default(),
            progress: None,
            log_end: None,
            stdout_copy: None,
        };
        capture.take(1, b"     Running").unwrap();
        capture.take(0, b"test one ... ok\n").unwrap();
        capture.take(0, b"no line end").unwrap();
        capture.flush(0).unwrap();
        capture.take(1, b" tests/one.rs\n").unwrap();
        capture.take(1, b"more").unwrap();
        capture.flush(1).unwrap();
        let tail: Vec<u8> = capture.tail.into_iter().collect();
        assert_eq!(
            String::from_utf8(tail).unwrap(),
            "test one ... ok\nno line end\n     Running tests/one.rs\nmore"
        );
    }
}

#[cfg(all(test, unix))]
mod stop_tests {
    use super::*;
    use crate::manifest::StopAt;
    use std::{collections::BTreeSet, os::unix::fs::PermissionsExt, sync::Arc};

    fn libtest() -> StopAt {
        StopAt {
            prefix: "test ".into(),
            suffix: " ... FAILED".into(),
            passed: " ... ok".into(),
            alone: vec!["--".into(), "--exact".into(), "{test}".into()],
        }
    }

    fn stop(names: &[&str]) -> Option<Watch> {
        Some(Watch::Stop(
            libtest(),
            Arc::new(names.iter().map(|name| (*name).to_owned()).collect()),
        ))
    }

    fn script(top: &Path, body: &str) {
        let path = top.join("suite");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn limits(seconds: u64) -> Limits {
        Limits {
            timeout: Duration::from_secs(seconds),
            ..Limits::default()
        }
    }

    #[test]
    fn a_run_stops_at_the_first_failed_line_of_a_test_that_passed_in_the_baseline() {
        let top = adlc_conformance::fixture::Scratch::temp("stop-first-failure");
        script(
            &top,
            "printf 'test a ... ok\\ntest b ... FAILED\\n'; sleep 30; printf 'test c ... ok\\n'",
        );
        let started = adlc_base::clock::now();
        let (ran, watched) =
            run_test_watched(&top, "./suite", &limits(60), stop(&["a", "b"])).unwrap();
        assert!(
            adlc_base::clock::since(started) < Duration::from_secs(20),
            "{ran:?}"
        );
        assert_eq!(watched.stopped.as_deref(), Some("test b ... FAILED"));
        assert_eq!(ran.exit, Exit::Signal);
        assert!(!ran.tail.contains("test c"), "{}", ran.tail);
    }

    #[test]
    fn a_failed_line_of_an_unknown_test_or_off_standard_output_runs_to_the_end() {
        let top = adlc_conformance::fixture::Scratch::temp("stop-only-known");
        // A line on standard error, a line that names a test the baseline did not pass, a line
        // with more text after the suffix, and a bare prefix and suffix do not stop the run.
        script(
            &top,
            "printf 'test b ... FAILED\\n' >&2; printf 'test fake ... FAILED\\ntest b ... FAILED later\\ntest  ... FAILED\\n'; sleep 0.1; exit 3",
        );
        let (ran, watched) = run_test_watched(&top, "./suite", &limits(60), stop(&["b"])).unwrap();
        assert_eq!(watched.stopped, None);
        assert_eq!(ran.exit, Exit::Code(3));
        // Without a watch, nothing stops the run.
        script(&top, "printf 'test b ... FAILED\\n'; sleep 0.1; exit 101");
        let (ran, watched) = run_test_watched(&top, "./suite", &limits(60), None).unwrap();
        assert_eq!(watched, Watched::default());
        assert_eq!(ran.exit, Exit::Code(101));
    }

    #[test]
    fn a_collecting_run_keeps_passed_names_and_notes_a_failed_line() {
        let top = adlc_conformance::fixture::Scratch::temp("stop-collect");
        script(
            &top,
            "printf 'running 2 tests\\ntest a::one ... ok\\ntest b ... ok\\ntest c ... ignored\\n'",
        );
        let watch = Some(Watch::Collect(libtest()));
        let (ran, watched) = run_test_watched(&top, "./suite", &limits(60), watch.clone()).unwrap();
        assert!(ran.passed());
        assert!(!watched.failed);
        assert_eq!(
            watched.passed,
            BTreeSet::from(["a::one".to_owned(), "b".to_owned()])
        );
        // A chain keeps the names of each of its parts.
        script(&top, "printf \"test $1 ... ok\\n\"");
        let parts = vec!["./suite one".to_owned(), "./suite two".to_owned()];
        let (ran, watched) =
            run_test_watched(&top, &chain(&parts), &limits(60), watch.clone()).unwrap();
        assert!(ran.passed());
        assert_eq!(
            watched.passed,
            BTreeSet::from(["one".to_owned(), "two".to_owned()])
        );
        // A passing run that prints a failed-test line is noted, so its command never stops.
        script(&top, "printf 'test a ... ok\\ntest a ... FAILED\\n'");
        let (ran, watched) = run_test_watched(&top, "./suite", &limits(60), watch).unwrap();
        assert!(ran.passed());
        assert!(watched.failed);
        assert_eq!(watched.stopped, None);
    }
}

#[cfg(all(test, unix))]
mod chain_tests {
    use super::*;

    /// Each row: the commands of a chain, whether the chain passes, and whether its last
    /// command ran. The last command of every row touches a marker file.
    #[test]
    fn a_chain_runs_its_commands_in_order_and_stops_at_the_first_failure() {
        let dir = adlc_conformance::fixture::Scratch::temp("command-chain");
        let rows: &[(&[&str], bool, bool)] = &[
            (&["true", "touch marker"], true, true),
            (&["true", "false", "touch marker"], false, false),
            (&["false", "touch marker"], false, false),
            (&["touch marker"], true, true),
        ];
        for (commands, passes, last_ran) in rows {
            let _ = std::fs::remove_file(dir.join("marker"));
            let commands: Vec<String> = commands.iter().map(|c| (*c).to_owned()).collect();
            let text = chain(&commands);
            // One command names itself and is no chain; several are a chain of ADLC.
            assert_eq!(
                chain_parts(&text).is_some(),
                commands.len() > 1,
                "{commands:?}"
            );
            let limits = Limits {
                kind: crate::trace::Kind::Test,
                timeout: Duration::from_secs(60),
                ..Limits::default()
            };
            let ran = run_test(&dir, &text, &limits).expect("chain runs");
            assert_eq!(ran.passed(), *passes, "{commands:?}");
            assert_eq!(dir.join("marker").exists(), *last_ran, "{commands:?}");
        }
        // Text that ADLC did not build is no chain, even with the same separator.
        assert!(chain_parts("true && touch marker-other").is_none());
    }
}

#[cfg(test)]
mod settle_tests {
    use super::*;
    use adlc_base::clock::Manual;

    /// Writes `release` after 20 s unless it is dropped first, so a fixture that waits for it
    /// ends even when ADLC never reaches the moment that releases it.
    struct Watchdog(Option<(mpsc::Sender<()>, thread::JoinHandle<()>)>);

    impl Watchdog {
        fn new(release: PathBuf) -> Self {
            let (done, until_done) = mpsc::channel::<()>();
            let handle = thread::spawn(move || {
                if let Err(mpsc::RecvTimeoutError::Timeout) =
                    until_done.recv_timeout(Duration::from_secs(20))
                {
                    let _ = std::fs::write(release, "");
                }
            });
            Self(Some((done, handle)))
        }
    }

    impl Drop for Watchdog {
        fn drop(&mut self) {
            if let Some((done, handle)) = self.0.take() {
                let _ = done.send(());
                let _ = handle.join();
            }
        }
    }

    /// Whether the process `pid` no longer runs. A zombie no longer runs.
    fn gone(pid: &str) -> bool {
        #[cfg(unix)]
        {
            let out = Command::new("ps")
                .args(["-o", "stat=", "-p", pid])
                .output()
                .unwrap();
            let stat = String::from_utf8_lossy(&out.stdout);
            stat.trim().is_empty() || stat.trim_start().starts_with('Z')
        }
        #[cfg(not(unix))]
        {
            !Command::new("sh")
                .args(["-c", &format!("kill -0 {pid}")])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        }
    }

    #[test]
    fn a_process_that_holds_the_output_past_the_settle_time_is_late_output() {
        let top = adlc_conformance::fixture::Scratch::temp("late-output");
        // The background process holds the output until ADLC has decided, then writes and ends.
        adlc_conformance::repo::write_executable(
            &top.join("late"),
            "#!/bin/sh\n(until [ -e release ]; do sleep 0.01; done; echo below) &\necho last >&2\nexit 3\n",
            0o755,
        );
        let release = top.join("release");
        let log = top.join("command.log");
        let _watchdog = Watchdog::new(release.clone());
        let clock = Manual::new();
        let _clock = clock.install();
        let read_log = log.clone();
        on_settle(Some(Box::new(move |moment| match moment {
            Settle::Exited => clock.advance(OUTPUT_SETTLE),
            Settle::Decided => {
                // The background process also holds the standard error open, so its reader
                // can still be behind on a loaded machine. Release the late line only after
                // the reader took `last`, so the tail keeps the order of the writes.
                let limit = std::time::Instant::now() + Duration::from_secs(20);
                while !std::fs::read_to_string(&read_log).is_ok_and(|text| text.contains("last\n"))
                {
                    assert!(
                        std::time::Instant::now() < limit,
                        "the reader never took the standard error"
                    );
                    thread::sleep(Duration::from_millis(2));
                }
                std::fs::write(&release, "").unwrap();
            }
        })));
        let limits = Limits {
            log: Some(log),
            ..Limits::default()
        };
        let ran = run(&top, "./late", &limits);
        on_settle(None);
        let ran = ran.unwrap();
        assert_eq!(ran.exit, Exit::Code(3));
        assert!(ran.late_output);
        assert_eq!(ran.stderr.as_deref(), Some("last\n"));
        assert!(ran.tail.ends_with("below\n"), "{}", ran.tail);
    }

    #[test]
    fn a_command_that_leaves_a_process_holding_its_output_fails() {
        let top = adlc_conformance::fixture::Scratch::temp("left-holder");
        // The background process writes its id, then waits for `release` before it touches
        // `escaped`. Only a kill can stop the touch.
        adlc_conformance::repo::write_executable(
            &top.join("wait"),
            "#!/bin/sh\nsh -c 'echo $$ > holder.tmp && mv holder.tmp holder.pid && until [ -e release ]; do sleep 0.01; done; touch escaped' &\nexit 0\n",
            0o755,
        );
        let release = top.join("release");
        let pid_file = top.join("holder.pid");
        let watchdog = Watchdog::new(release.clone());
        let clock = Manual::new();
        let _clock = clock.install();
        let started = pid_file.clone();
        on_settle(Some(Box::new(move |moment| {
            if moment != Settle::Exited {
                return;
            }
            // The holder runs when ADLC decides, so the kill must reach it.
            let limit = std::time::Instant::now() + Duration::from_secs(20);
            while !started.exists() {
                assert!(
                    std::time::Instant::now() < limit,
                    "the holder never started"
                );
                thread::sleep(Duration::from_millis(2));
            }
            clock.advance(OUTPUT_DRAIN);
        })));
        let start = adlc_base::clock::now();
        let result = run(
            &top,
            "./wait",
            &Limits {
                timeout: Duration::from_secs(10),
                ..Limits::default()
            },
        );
        let elapsed = adlc_base::clock::since(start);
        on_settle(None);
        // A holder that still runs touches `escaped` now and then ends.
        std::fs::write(&release, "").unwrap();
        drop(watchdog);
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let limit = std::time::Instant::now() + Duration::from_secs(20);
        while !gone(pid.trim()) {
            assert!(
                std::time::Instant::now() < limit,
                "the output-holding child survived"
            );
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !top.join("escaped").exists(),
            "the output-holding child must be stopped"
        );
        let error = result.unwrap_err();
        assert!(error.message.contains("holding its output"), "{error}");
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }
}
