//! The machine-wide lock for heavy steps: builds, test suites and mutation.
//!
//! The lock is best effort. When the lock file cannot be opened or locked, the
//! step runs without it and the core prints a warning. The lock is per user: the
//! file names carry the user id, and the core opens both files without following
//! a symbolic link and refuses a file that another user owns. A run that waits does so
//! before its step budget starts, for at most [`WAIT_CAP`].
use crate::refusal::Refusal;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The longest a run waits for the lock. It exceeds one full step budget, so a
/// single holder can finish its step before a waiter gives up.
pub(crate) const WAIT_CAP: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_millis(100);
const HOLDER_LIMIT: usize = 120;

/// The user id that scopes the lock, so users of one host do not share files.
#[cfg(unix)]
fn user() -> String {
    euid().to_string()
}

/// The effective user id. This is a call into the C library, a boundary with
/// the operating system; the standard library has no safe form of it.
#[cfg(unix)]
#[allow(unsafe_code)]
pub(crate) fn euid() -> u32 {
    // SAFETY: `geteuid` takes no arguments, cannot fail and touches no memory.
    unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn user() -> String {
    "user".into()
}

fn lock_file() -> String {
    format!("adlc-next-heavy-step-{}.lock", user())
}

fn holder_file() -> String {
    format!("adlc-next-heavy-step-{}.holder", user())
}

/// Opens `path` for read and write: created with mode 0600 when missing, never
/// through a symbolic link, and refused when another user owns it.
fn open_private(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!(
                "cannot open {} without following a link: {error}",
                path.display()
            ),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if file.metadata()?.uid() != euid() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} belongs to another user", path.display()),
            ));
        }
    }
    Ok(file)
}

/// Checks that this user can open the lock files, for `doctor`. A lock that
/// another run holds is not a problem. Returns the warning text when it fails.
pub(crate) fn probe(dir: &Path) -> Option<String> {
    let opened = open_private(&dir.join(lock_file()))
        .and_then(|file| match file.try_lock() {
            Ok(()) => {
                drop(crate::file_lock::Held::new(file));
                Ok(())
            }
            Err(std::fs::TryLockError::WouldBlock) => Ok(()),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        })
        .and_then(|()| open_private(&dir.join(holder_file())).map(drop));
    opened.err().map(|error| {
        format!(
            "machine-lock: warning: heavy steps would run without the machine lock: {error}. Fix: remove the file or link, or set TMPDIR to a folder that only you can write."
        )
    })
}
/// True when a command of another core's check started this process. That core
/// holds the lock for its whole check, so this core runs under it and takes none.
///
/// Only the lock choice in `Engine::new` reads this. The lock is best effort and only
/// spaces out heavy work: no gate, proof, certificate or refusal reads the variable,
/// so setting it by hand cannot make a step pass.
pub(crate) fn inherited() -> bool {
    std::env::var_os(adlc_packs::command::MACHINE_LOCK_ENV).as_deref()
        == Some(std::ffi::OsStr::new(adlc_packs::command::MACHINE_LOCK_HELD))
}

/// The steps whose core check runs builds, test suites or mutation.
pub(crate) fn heavy(step: &str) -> bool {
    matches!(step, "test-first" | "base-proof" | "build" | "mutation")
}

/// Holds the lock until it drops. The drop clears the holder note first, while
/// the lock is still held, so a new holder's note is never cleared.
pub(crate) struct Guard {
    file: File,
    holder: PathBuf,
}

impl Drop for Guard {
    /// Clears the note, then unlocks. Closing the file alone does not free the lock
    /// while another handle to it is open: a child process that another thread forks
    /// holds one until it starts its program, so a later `acquire` would find the lock
    /// busy.
    fn drop(&mut self) {
        write_note(&self.holder, "");
        let _ = self.file.unlock();
    }
}

/// Replaces the holder note. A failure is ignored: the note only informs waiters.
fn write_note(path: &Path, text: &str) {
    use std::io::Write;
    if let Ok(mut file) = open_private(path)
        && file.set_len(0).is_ok()
    {
        let _ = file.write_all(text.as_bytes());
    }
}

/// Takes the lock in `dir`. `holder` names this run and step for waiters.
/// When another run holds the lock, `waiting` gets the text of what this run
/// waits for, once, before the wait starts. After `cap` the wait refuses.
pub(crate) fn acquire(
    dir: &Path,
    holder: &str,
    cap: Duration,
    waiting: &mut dyn FnMut(&str),
) -> Result<Option<Guard>, Refusal> {
    let warning = |error: &dyn std::fmt::Display| {
        eprintln!("Warning: continuing without the machine build lock: {error}.");
        Ok(None)
    };
    let file = match open_private(&dir.join(lock_file())) {
        Ok(file) => file,
        Err(error) => return warning(&error),
    };
    let holder_path = dir.join(holder_file());
    let mut waited: Option<(Instant, String)> = None;
    loop {
        match file.try_lock() {
            Ok(()) => {
                write_note(&holder_path, &note_text(holder));
                return Ok(Some(Guard {
                    file,
                    holder: holder_path,
                }));
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(error)) => return warning(&error),
        }
        let (started, owner) = waited.get_or_insert_with(|| {
            let owner = read_holder(&holder_path);
            waiting(&format!(
                "The machine-wide lock for builds, test suites and mutation. {owner} holds it."
            ));
            (Instant::now(), owner)
        });
        let elapsed = started.elapsed();
        if elapsed >= cap {
            return Err(Refusal::new(
                "machine-busy",
                format!(
                    "The run waited {} s for the machine-wide lock for builds, test suites and mutation. {owner} still holds it.",
                    elapsed.as_secs()
                ),
                "Let the other run's step finish, then call done again.",
            ));
        }
        std::thread::sleep(POLL.min(cap - elapsed));
    }
}

/// The lock for one heavy check. A free lock is held for the whole check. A
/// busy lock is waited for only when the check tries to start a command.
pub(crate) struct Slot {
    dir: PathBuf,
    holder: String,
    guard: Option<Guard>,
    busy: Option<String>,
    note: Option<PathBuf>,
}

impl Slot {
    /// Tries the lock once, without a wait.
    pub(crate) fn try_take(dir: &Path, holder: &str) -> Slot {
        let mut busy = None;
        let guard = acquire(dir, holder, Duration::ZERO, &mut |text| {
            busy = Some(text.to_string())
        })
        .unwrap_or_default();
        Slot {
            dir: dir.into(),
            holder: holder.into(),
            guard,
            busy,
            note: None,
        }
    }

    /// Records each wait in `run_dir`, so the dashboard can show it while it lasts.
    pub(crate) fn noting_in(mut self, run_dir: &Path) -> Slot {
        self.note = Some(run_dir.join(WAIT_NOTE));
        self
    }

    /// What the check may wait for, when another run holds the lock.
    pub(crate) fn waits_for(&self) -> Option<&str> {
        self.busy.as_deref()
    }

    /// Waits for a busy lock, up to `cap`, before work that always runs commands.
    pub(crate) fn hold(&mut self, cap: Duration) -> Result<(), Refusal> {
        if self.busy.take().is_some() {
            let note = self.note.as_deref();
            let result = crate::timing::machine_wait(|| {
                acquire(&self.dir, &self.holder, cap, &mut |text| {
                    if let Some(note) = note {
                        write_wait_note(note, text);
                    }
                })
            });
            if let Some(note) = note {
                let _ = std::fs::remove_file(note);
            }
            self.guard = result?;
        }
        Ok(())
    }

    /// Runs `check`. When another run holds the lock, commands are closed on
    /// the first try. If the check tried to start one, the slot waits for the
    /// lock, up to `cap`, and runs `check` again from the start. The second try
    /// starts after the wait, so the wait is outside its step budget.
    pub(crate) fn run<T>(
        &mut self,
        cap: Duration,
        mut check: impl FnMut() -> T,
    ) -> Result<T, Refusal> {
        if self.busy.is_none() {
            return Ok(check());
        }
        let (out, tripped) = adlc_packs::command::with_commands_closed(&mut check);
        if !tripped {
            return Ok(out);
        }
        self.hold(cap)?;
        Ok(check())
    }
}

const WAIT_NOTE: &str = "machine-wait.json";

fn write_wait_note(path: &Path, text: &str) {
    let note = serde_json::json!({"since": crate::engine::now_millis(), "holder": text});
    let _ = std::fs::write(path, note.to_string());
}

/// A wait that the run in `run_dir` is in now: when it began and what it waits for.
/// A note older than [`WAIT_CAP`] is left over from a run that died, so it is ignored.
pub(crate) fn waiting(run_dir: &Path, now: u64) -> Option<(u64, String)> {
    let note: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(run_dir.join(WAIT_NOTE)).ok()?).ok()?;
    let since = note["since"].as_u64()?;
    let age = now.saturating_sub(since);
    if age > WAIT_CAP.as_millis() as u64 + 60_000 {
        return None;
    }
    let holder: String = note["holder"]
        .as_str()?
        .chars()
        .filter(|c| !c.is_control())
        .take(2 * HOLDER_LIMIT)
        .collect();
    Some((since, holder))
}

/// The holder note: the holder text on the first line, then the process id and
/// start time of the holding core on the second. A waiter names the holder
/// only while that process still runs.
fn note_text(holder: &str) -> String {
    let pid = std::process::id();
    let start = adlc_packs::command::process_start(pid).map_or("-".into(), |t| t.to_string());
    format!("{holder}\n{pid} {start}")
}

/// Whether the process that the note's second line names still runs. A note
/// without that line has no process to check, so it does not name a holder.
fn holder_lives(line: Option<&str>) -> bool {
    let mut words = line.unwrap_or_default().split_whitespace();
    let Some(pid) = words.next().and_then(|pid| pid.parse::<u32>().ok()) else {
        return false;
    };
    let start = words.next().and_then(|start| start.parse::<u64>().ok());
    adlc_packs::command::process_lives(pid, start)
}

/// The holder note is free text from another process: keep one short line.
/// A note whose process is gone names no holder: a core that was killed left it.
fn read_holder(path: &Path) -> String {
    use std::io::Read;
    let mut text = String::new();
    // Not `open_private`: reading must not create the file. Non-blocking mode
    // keeps a FIFO or device at the note's path from blocking the open.
    let opened = {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        options.open(path)
    };
    // Only a regular file is a note. Anything else names no holder.
    if let Ok(mut file) = opened
        && file.metadata().is_ok_and(|meta| meta.is_file())
    {
        let _ = file.by_ref().take(4096).read_to_string(&mut text);
    }
    let mut lines = text.lines();
    let line: String = lines
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(HOLDER_LIMIT)
        .collect();
    let line = line.trim();
    if line.is_empty() || !holder_lives(lines.next()) {
        "Another run".into()
    } else {
        format!("Run {line}")
    }
}

/// The holder note for a run's step.
pub(crate) fn holder(run: &str, step: &str) -> String {
    format!("{run} at {step}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn dir(name: &str) -> crate::testutil::Scratch {
        crate::testutil::Scratch::temp(&format!("machine-lock-{name}"))
    }

    fn take(dir: &Path, run: &str) -> Guard {
        acquire(dir, &holder(run, "build"), Duration::ZERO, &mut |_| {
            panic!("the lock was free")
        })
        .unwrap()
        .unwrap()
    }

    #[test]
    fn heavy_steps_are_builds_tests_and_mutation() {
        for step in ["test-first", "base-proof", "build", "mutation"] {
            assert!(heavy(step), "{step}");
        }
        for step in ["plan", "static-checks", "review", "pull-request"] {
            assert!(!heavy(step), "{step}");
        }
    }

    #[test]
    fn a_free_lock_is_taken_without_a_wait() {
        let dir = dir("free");
        let guard = take(&dir, "T-1");
        let note = std::fs::read_to_string(dir.join(holder_file())).unwrap();
        assert_eq!(note.lines().next(), Some("T-1 at build"));
        assert_eq!(
            note.lines().nth(1).and_then(|l| l.split(' ').next()),
            Some(std::process::id().to_string().as_str())
        );
        drop(guard);
        assert_eq!(
            std::fs::read_to_string(dir.join(holder_file())).unwrap(),
            ""
        );
        drop(take(&dir, "T-2"));
    }

    #[test]
    fn a_dropped_guard_frees_the_lock_while_another_handle_is_open() {
        let dir = dir("inherited");
        let guard = take(&dir, "T-1");
        // A child process that another thread forked holds a copy of the handle
        // until it starts its program. A duplicate handle stands in for it.
        let copy = guard.file.try_clone().unwrap();
        drop(guard);
        drop(take(&dir, "T-2"));
        drop(copy);
    }

    #[test]
    fn a_second_run_waits_for_the_holder_and_then_runs() {
        let dir = dir("contend");
        let first = take(&dir, "T-1");
        let (started, waiting) = mpsc::channel();
        let waiter = {
            let dir = dir.to_path_buf();
            std::thread::spawn(move || {
                let guard = acquire(&dir, &holder("T-2", "mutation"), WAIT_CAP, &mut |text| {
                    started.send(text.to_string()).unwrap()
                })
                .unwrap()
                .unwrap();
                let note = std::fs::read_to_string(dir.join(holder_file())).unwrap();
                drop(guard);
                note
            })
        };
        // The start marker: the waiter has found the lock busy and said why.
        let text = waiting.recv().unwrap();
        assert!(text.contains("Run T-1 at build holds it"), "{text}");
        // The release marker: the first run's step ends.
        drop(first);
        assert_eq!(
            waiter.join().unwrap().lines().next(),
            Some("T-2 at mutation")
        );
    }

    #[test]
    fn the_wait_refuses_at_the_cap_and_names_the_holder() {
        let dir = dir("cap");
        let _first = take(&dir, "T-1");
        let mut frames = Vec::new();
        let refusal = match acquire(
            &dir,
            &holder("T-2", "test-first"),
            Duration::ZERO,
            &mut |t| frames.push(t.to_string()),
        ) {
            Err(refusal) => refusal,
            Ok(_) => panic!("the busy lock was taken"),
        };
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(refusal.code, "machine-busy");
        assert!(
            refusal.message.contains("Run T-1 at build"),
            "{}",
            refusal.message
        );
        assert!(refusal.next.contains("call done"), "{}", refusal.next);
    }

    #[test]
    fn a_missing_or_odd_holder_note_reads_as_another_run() {
        let dir = dir("holder");
        let path = dir.join(holder_file());
        assert_eq!(read_holder(&path), "Another run");
        let me = format!("{}", std::process::id());
        std::fs::write(
            &path,
            format!("T-9\u{1b}[2J at build\n{me} -\n{}", "x".repeat(500)),
        )
        .unwrap();
        assert_eq!(read_holder(&path), "Run T-9[2J at build");
        std::fs::write(&path, format!("{}\n{me} -", "y".repeat(500))).unwrap();
        assert_eq!(read_holder(&path).len(), "Run ".len() + HOLDER_LIMIT);
    }

    /// A process id that no process uses: a child that has ended and been reaped.
    fn dead_pid() -> u32 {
        let mut child = std::process::Command::new(if cfg!(windows) { "cmd" } else { "true" })
            .args(if cfg!(windows) {
                vec!["/C", "exit"]
            } else {
                vec![]
            })
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    #[test]
    fn a_note_of_a_dead_or_unrecorded_process_names_no_holder() {
        let dir = dir("dead-holder");
        let path = dir.join(holder_file());
        std::fs::write(&path, format!("T-3 at build\n{} -", dead_pid())).unwrap();
        assert_eq!(read_holder(&path), "Another run");
        // No process line: the note cannot be checked, so it names nobody.
        std::fs::write(&path, "T-3 at build").unwrap();
        assert_eq!(read_holder(&path), "Another run");
        // The id of a live process with another start time is a reused id.
        #[cfg(target_os = "linux")]
        {
            let start = adlc_packs::command::process_start(std::process::id()).unwrap();
            std::fs::write(
                &path,
                format!("T-3 at build\n{} {}", std::process::id(), start + 1),
            )
            .unwrap();
            assert_eq!(read_holder(&path), "Another run");
            std::fs::write(
                &path,
                format!("T-3 at build\n{} {start}", std::process::id()),
            )
            .unwrap();
            assert_eq!(read_holder(&path), "Run T-3 at build");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_holder_note_names_no_holder_without_blocking() {
        let dir = dir("fifo-holder");
        let path = dir.join(holder_file());
        let status = std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(read_holder(&path)).unwrap());
        let read = receive
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("reading a FIFO note must not block");
        assert_eq!(read, "Another run");
    }

    #[cfg(unix)]
    #[test]
    fn a_pre_created_symlink_is_not_followed() {
        let dir = dir("symlink");
        let target = dir.join("victim");
        std::fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, dir.join(holder_file())).unwrap();
        let guard = take(&dir, "T-1");
        drop(guard);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        let warning = probe(&dir).expect("a linked holder note warns");
        assert!(warning.contains("machine-lock: warning"), "{warning}");
        std::fs::remove_file(dir.join(holder_file())).unwrap();
        std::fs::remove_file(dir.join(lock_file())).unwrap();
        std::os::unix::fs::symlink(&target, dir.join(lock_file())).unwrap();
        let guard = acquire(&dir, "T-2 at build", Duration::ZERO, &mut |_| {}).unwrap();
        assert!(guard.is_none(), "a linked lock file is refused");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }

    #[cfg(unix)]
    #[allow(unsafe_code)]
    #[test]
    fn a_file_of_another_user_is_refused() {
        // Only root can give a file away. Other users skip: the check is the same code.
        if euid() != 0 {
            return;
        }
        use std::os::unix::ffi::OsStrExt;
        let dir = dir("foreign");
        let path = dir.join(lock_file());
        std::fs::write(&path, "").unwrap();
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c` is a valid NUL-ended path; -1 leaves the group unchanged.
        assert_eq!(unsafe { libc::chown(c.as_ptr(), 12345, u32::MAX) }, 0);
        let guard = acquire(&dir, "T-1 at build", Duration::ZERO, &mut |_| {}).unwrap();
        assert!(guard.is_none());
        let warning = probe(&dir).expect("a foreign file warns");
        assert!(warning.contains("another user"), "{warning}");
    }

    #[cfg(unix)]
    #[test]
    fn the_files_are_private_and_probe_is_quiet_for_a_busy_lock() {
        use std::os::unix::fs::PermissionsExt;
        let dir = dir("mode");
        let _guard = take(&dir, "T-1");
        for name in [lock_file(), holder_file()] {
            let mode = std::fs::metadata(dir.join(name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(probe(&dir), None);
    }
}
