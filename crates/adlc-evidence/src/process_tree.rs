//! The process tree of one network git call: git and the helpers that it starts, such as
//! `git-remote-https`.
//!
//! A kill of git alone does not reach its helpers. So the runner starts a network git in a
//! tree, and a stop ends the whole tree.
//!
//! - Unix: git starts in its own process group. A watchdog joins the group: a small `sh` that
//!   holds a pipe from the core. When the core ends without a word on the pipe, the watchdog
//!   reads end of file and sends `SIGKILL` to the group. While the watchdog lives, no other
//!   process can take the group id, so a kill of the group never reaches another process. On
//!   Linux, git also gets `SIGKILL` when the core thread that started it ends, which covers a
//!   core that ends before its watchdog starts.
//! - Windows: git starts in a job object that ends its processes when the job closes. A stop
//!   terminates the job, and the end of the core closes it. A helper that git started before it
//!   joined the job stays outside it.
//!
//! A process that calls `setsid` or `setpgid` leaves the group. No stop reaches it.
//!
//! This is a boundary with the operating system: the standard library has no safe form of
//! these calls, so this module uses `unsafe` for them only.
#![allow(unsafe_code)]

use std::process::{Child, Command};

/// The tree of one started network git. Call [`Tree::kill`] when the core stops waiting for
/// it. Drop the tree after git was reaped: then the watchdog exits and ends no process.
pub(crate) struct Tree {
    #[cfg(unix)]
    watchdog: Option<Watchdog>,
    #[cfg(windows)]
    job: Option<job::Job>,
}

/// Starts `command` in a tree of its own. Fails closed: a git without its watchdog does not run.
pub(crate) fn spawn(command: &mut Command) -> std::io::Result<(Child, Tree)> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        #[cfg(target_os = "linux")]
        end_with_parent(command);
        let mut child = command.spawn()?;
        // The group leader has not been reaped yet, so the group still exists.
        match Watchdog::start(child.id()) {
            Ok(watchdog) => Ok((
                child,
                Tree {
                    watchdog: Some(watchdog),
                },
            )),
            Err(e) => {
                let _ = signal_group(child.id());
                let _ = child.wait();
                Err(std::io::Error::new(
                    e.kind(),
                    format!("cannot start the git watchdog `/bin/sh`: {e}"),
                ))
            }
        }
    }
    #[cfg(windows)]
    {
        let child = command.spawn()?;
        // Without a job, a stop still ends git itself.
        let job = job::Job::hold(&child).ok();
        Ok((child, Tree { job }))
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok((command.spawn()?, Tree {}))
    }
}

impl Tree {
    /// Ends every process of the tree, git included. Call it before the caller reaps git, or
    /// right after: on Unix the watchdog holds the group id until the tree drops. An error means
    /// that no process got the kill.
    pub(crate) fn kill(&self, child: &mut Child) -> std::io::Result<()> {
        #[cfg(unix)]
        if self.watchdog.is_some() && signal_group(child.id()).is_ok() {
            return Ok(());
        }
        #[cfg(windows)]
        if let Some(job) = &self.job
            && job.terminate().is_ok()
        {
            return Ok(());
        }
        child.kill()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(watchdog) = self.watchdog.take() {
            watchdog.release();
        }
        #[cfg(windows)]
        drop(self.job.take());
    }
}

/// Reads one line from the core. End of file before the line means that the core ended: the
/// group, the watchdog with it, gets `SIGKILL`. The kill runs as a job of its own group
/// (`set -m`): on macOS a `SIGKILL` that a member sends to its own group ends the sender and
/// can miss the other members.
#[cfg(unix)]
const WATCHDOG_SCRIPT: &str = r#"read -r line || { set -m; kill -s KILL -- "-$1" & wait; }"#;

/// A member of the group that ends the group when the core ends.
#[cfg(unix)]
struct Watchdog {
    child: Child,
    pipe: std::io::PipeWriter,
}

#[cfg(unix)]
impl Watchdog {
    fn start(pgid: u32) -> std::io::Result<Self> {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;
        // The standard library opens the pipe close-on-exec. On Linux that is atomic, so no
        // other child holds the end that the core writes to. On macOS a child that another
        // thread starts at the same moment can keep that end: then the watchdog does not see
        // the end of the core, and a stop still ends the group.
        let (reader, pipe) = std::io::pipe()?;
        let child = Command::new("/bin/sh")
            .args(["-c", WATCHDOG_SCRIPT, "adlc-next-git-watchdog"])
            .arg(pgid.to_string())
            .process_group(i32::try_from(pgid).map_err(std::io::Error::other)?)
            .stdin(reader)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self { child, pipe })
    }

    /// Lets the watchdog exit without a kill, and reaps it. After a stop it is already gone.
    fn release(mut self) {
        use std::io::Write;
        let _ = self.pipe.write_all(b"end\n");
        drop(self.pipe);
        let _ = self.child.wait();
    }
}

/// Sends `SIGKILL` to the command when the thread that started it ends, for example when the
/// core is killed before the watchdog starts.
#[cfg(target_os = "linux")]
fn end_with_parent(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    const PR_SET_PDEATHSIG: std::ffi::c_int = 1;
    const SIGKILL: std::ffi::c_ulong = 9;
    const ESRCH: i32 = 3;
    // OS boundary: the standard library has no call for the parent-death signal, so the child
    // calls `prctl` itself.
    unsafe extern "C" {
        fn prctl(option: std::ffi::c_int, ...) -> std::ffi::c_int;
    }
    let parent = std::process::id();
    // SAFETY: the closure runs in the child between fork and exec. It calls only `prctl` and
    // `getppid`, which are async-signal-safe, and it does not allocate or take a lock.
    unsafe {
        command.pre_exec(move || {
            if prctl(PR_SET_PDEATHSIG, SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The core ended before the signal was set: do not start.
            if std::os::unix::process::parent_id() != parent {
                return Err(std::io::Error::from_raw_os_error(ESRCH));
            }
            Ok(())
        });
    }
}

/// Sends `SIGKILL` to the process group `pgid`.
#[cfg(unix)]
fn signal_group(pgid: u32) -> std::io::Result<()> {
    const SIGKILL: std::ffi::c_int = 9;
    // OS boundary: the standard library can signal one child, not a process group.
    unsafe extern "C" {
        fn kill(pid: i32, signal: std::ffi::c_int) -> std::ffi::c_int;
    }
    let pgid = i32::try_from(pgid).map_err(std::io::Error::other)?;
    // A group id of 0 or 1 would signal the core's own group or every process.
    if pgid <= 1 {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    // SAFETY: `kill` reads no memory of ours. A negative id names the group that git leads.
    // The caller keeps the watchdog alive in that group, so the id still names it.
    if unsafe { kill(-pgid, SIGKILL) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    /// A job that holds one git and its helpers. Closing the job, also at the end of the core,
    /// ends every process that is still in it.
    pub(super) struct Job(HANDLE);

    impl Job {
        /// Puts `child` in a new job. A helper that git started before this call stays
        /// outside the job.
        pub(super) fn hold(child: &Child) -> std::io::Result<Self> {
            // SAFETY: null attributes and a null name make an unnamed job with the default
            // security. The call reads no memory of ours.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let job = Self(handle);
            // SAFETY: the structure is plain data; all zero bytes are a valid value.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `limits` is a readable buffer of the size given, and the job handle is
            // open until `job` drops.
            let set = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    u32::try_from(std::mem::size_of_val(&limits)).expect("small structure"),
                )
            };
            if set == 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: both handles are open for this call: `job` until it drops and the
            // child's process handle until `child` drops.
            if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle() as HANDLE) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(job)
        }

        /// Ends every process of the job, also one whose parent has ended.
        pub(super) fn terminate(&self) -> std::io::Result<()> {
            // SAFETY: the job handle is open until `self` drops.
            if unsafe { TerminateJobObject(self.0, 1) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is open and nothing uses it after this call.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
