//! A Windows Job Object for each started command.
//!
//! Windows has no process groups that outlive their leader. A job holds the
//! command and every process that it starts. The job answers how many of those
//! processes still run, so the core can tell a process that holds the
//! command's output from a reader thread that the machine runs late.
//!
//! This is a boundary with the operating system: the standard library has no
//! safe form of these calls, so this module uses `unsafe` for them only.
#![allow(unsafe_code)]

use std::os::windows::io::AsRawHandle;
use std::process::Child;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JobObjectBasicAccountingInformation, QueryInformationJobObject, TerminateJobObject,
};

/// A job that holds one command and its descendants. Closing the job ends no
/// process: the core stops processes with `taskkill` as before.
pub(crate) struct Job(HANDLE);

// SAFETY: a job handle is a kernel object handle. Any thread can use or close it.
unsafe impl Send for Job {}

impl Job {
    /// Puts `child` in a new job. A child that started a process before this
    /// call leaves that process outside the job.
    pub(crate) fn hold(child: &Child) -> std::io::Result<Self> {
        // SAFETY: null attributes and a null name make an unnamed job with the
        // default security. The call reads no memory of ours.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let job = Self(handle);
        // SAFETY: both handles are open for this call: `job` until it drops and
        // the child's process handle until `child` drops.
        let assigned = unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle() as HANDLE) };
        if assigned == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(job)
    }

    /// How many processes of the job still run.
    pub(crate) fn active_processes(&self) -> std::io::Result<u32> {
        // SAFETY: the structure is plain data; all zero bytes are a valid value.
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is a writable buffer of the size given, and the job
        // handle is open until `self` drops.
        let ok = unsafe {
            QueryInformationJobObject(
                self.0,
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                u32::try_from(std::mem::size_of_val(&info)).expect("small structure"),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    /// Stops every process of the job, also one whose parent has ended, which
    /// `taskkill /T` no longer finds.
    pub(crate) fn terminate(&self) -> std::io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::Job;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// Waits until the job holds `count` processes. The count drops as each process ends.
    fn settles_at(job: &Job, count: u32) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            if job.active_processes().unwrap() == count {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn a_job_counts_its_command_until_the_command_ends() {
        // `ping -n 30` runs for about 29 seconds unless it is stopped.
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let job = Job::hold(&child).unwrap();
        assert_eq!(job.active_processes().unwrap(), 1);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(settles_at(&job, 0));
    }

    #[test]
    fn a_job_counts_a_process_that_outlives_its_command() {
        let mut child = Command::new("cmd")
            .args(["/d", "/c", "start", "/b", "ping", "-n", "4", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let job = Job::hold(&child).unwrap();
        child.wait().unwrap();
        // `cmd` has ended; the `ping` that it started still runs in the job, then ends.
        assert!(settles_at(&job, 1));
        assert!(settles_at(&job, 0));
    }
}
