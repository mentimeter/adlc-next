//! Check command process groups that outlive a killed core.
//!
//! Each command starts in its own process group. On Linux the group leader
//! also gets `SIGKILL` when the core's thread that started it ends. While a
//! run folder is set for the thread, each started group has a record in
//! `<run folder>/check-groups/<pid>.json`. The record goes away when the
//! command ends. A record that is still there names a group that a killed core
//! left behind; [`end_recorded`] ends that group before the next check.
//!
//! Fail safe: the core ends a group only when it can show that the group is
//! the recorded one. Otherwise it removes the record and leaves every process.
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// The folder in the run folder that holds one record for each living group.
pub const GROUPS_DIR: &str = "check-groups";
/// Each command of a recorded group carries the group's token in this variable.
pub const TOKEN_ENV: &str = "ADLC_NEXT_CHECK_GROUP";

thread_local! {
    static RUN_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Runs `f` with `dir` as the run folder that records the groups of the
/// commands that `f` starts on this thread.
pub fn recording_in<T>(dir: &Path, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RUN_DIR.with(|run_dir| *run_dir.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(RUN_DIR.with(|run_dir| run_dir.replace(Some(dir.to_path_buf()))));
    f()
}

/// The record of one started group. Dropping it removes the record, so drop it
/// only after the command ended and its group was stopped.
pub(crate) struct Record(Option<PathBuf>);

impl Drop for Record {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Starts `command` in its own process group, tied to the core, and records
/// the group when a run folder is set for this thread.
pub(crate) fn spawn(command: &mut Command) -> std::io::Result<(Child, Record)> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(target_os = "linux")]
    end_with_parent(command);
    let dir = RUN_DIR.with(|run_dir| run_dir.borrow().clone());
    let token = dir.as_ref().map(|_| new_token());
    if let Some(token) = &token {
        command.env(TOKEN_ENV, token);
    }
    let started = now_millis();
    let child = command.spawn()?;
    let record = match (dir, token) {
        (Some(dir), Some(token)) => write_record(&dir, &child, &token, started),
        _ => None,
    };
    Ok((child, Record(record)))
}

/// Best effort: a group without a record still stops with its command.
fn write_record(dir: &Path, child: &Child, token: &str, started: u64) -> Option<PathBuf> {
    let groups = dir.join(GROUPS_DIR);
    std::fs::create_dir_all(&groups).ok()?;
    let path = groups.join(format!("{}.json", child.id()));
    let core = std::process::id();
    let record = json!({
        "pgid": child.id(),
        "token": token,
        "started": started,
        "core": core,
        "coreStart": process_start(core),
    });
    std::fs::write(&path, format!("{record}\n")).ok()?;
    Some(path)
}

fn new_token() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}-{nanos:x}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    )
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
}

/// Ends each group recorded in `dir` that a core left behind, and removes its
/// record. A group that the core cannot show to be the recorded one stays. A
/// record whose core still lives stays too: that core ends its own group.
/// Returns the process group ids that it ended.
pub fn end_recorded(dir: &Path) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(dir.join(GROUPS_DIR)) else {
        return Vec::new();
    };
    let mut ended = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let record = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let Some(record) = record.as_ref().and_then(Parsed::read) else {
            let _ = std::fs::remove_file(&path);
            continue;
        };
        if core_lives(&record) {
            continue;
        }
        if is_recorded_group(&record) && end(record.pgid) {
            ended.push(record.pgid);
        }
        let _ = std::fs::remove_file(&path);
    }
    ended
}

struct Parsed<'a> {
    pgid: u32,
    token: &'a str,
    #[cfg_attr(not(windows), allow(dead_code))]
    started: u64,
    core: u32,
    core_start: Option<u64>,
}

impl<'a> Parsed<'a> {
    fn read(value: &'a Value) -> Option<Self> {
        let id = |key| {
            value[key]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n > 1)
        };
        Some(Self {
            pgid: id("pgid")?,
            token: value["token"].as_str().filter(|t| !t.is_empty())?,
            started: value["started"].as_u64()?,
            core: id("core")?,
            core_start: value["coreStart"].as_u64(),
        })
    }
}

/// A recorded core that still runs, or a process that reuses its id: in both
/// cases the group stays.
fn core_lives(record: &Parsed) -> bool {
    if record.core == std::process::id() {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        match (process_start(record.core), record.core_start) {
            (None, _) => false,
            (Some(now), Some(then)) => now == then,
            (Some(_), None) => true,
        }
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        quiet(Command::new("/bin/kill").args(["-0", &record.core.to_string()]))
    }
    #[cfg(windows)]
    {
        // A found process prints a quoted CSV row; none prints a plain notice.
        Command::new("tasklist")
            .args([
                "/NH",
                "/FO",
                "CSV",
                "/FI",
                &format!("PID eq {}", record.core),
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains('"'))
    }
}

/// Linux: a member of the group carries the recorded token in its environment.
#[cfg(target_os = "linux")]
fn is_recorded_group(record: &Parsed) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    let marker = format!("{TOKEN_ENV}={}", record.token);
    entries.flatten().any(|entry| {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            return false;
        };
        stat_fields(pid).is_some_and(|fields| {
            fields.get(2).and_then(|g| g.parse::<u32>().ok()) == Some(record.pgid)
        }) && std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|environ| {
            environ
                .split(|&byte| byte == 0)
                .any(|variable| variable == marker.as_bytes())
        })
    })
}

/// Other Unix systems: `ps -E` shows a member of the group with the token.
#[cfg(all(unix, not(target_os = "linux")))]
fn is_recorded_group(record: &Parsed) -> bool {
    let marker = format!("{TOKEN_ENV}={}", record.token);
    let Ok(out) = Command::new("ps")
        .args(["-A", "-E", "-ww", "-o", "pgid=", "-o", "command="])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    String::from_utf8_lossy(&out.stdout).lines().any(|line| {
        let line = line.trim_start();
        line.split_whitespace()
            .next()
            .and_then(|g| g.parse::<u32>().ok())
            == Some(record.pgid)
            && line.split_whitespace().any(|word| word == marker)
    })
}

/// Windows has no process groups. The recorded leader must still run and have
/// started within a few seconds of the record; then its tree ends.
#[cfg(windows)]
fn is_recorded_group(record: &Parsed) -> bool {
    let _ = record.token;
    let script = format!(
        "$p = Get-CimInstance Win32_Process -Filter 'ProcessId={}'; if ($p) {{ ([DateTimeOffset]$p.CreationDate).ToUnixTimeMilliseconds() }}",
        record.pgid
    );
    let Ok(out) = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u64>()
        .is_ok_and(|created| created.abs_diff(record.started) < 5000)
}

fn end(pgid: u32) -> bool {
    #[cfg(unix)]
    {
        // Without `--`, procps-ng reads the negative group id as an option.
        quiet(Command::new("/bin/kill").args(["-s", "KILL", "--", &format!("-{pgid}")]))
    }
    #[cfg(windows)]
    {
        quiet(Command::new("taskkill").args(["/F", "/T", "/PID", &pgid.to_string()]))
    }
}

fn quiet(command: &mut Command) -> bool {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The fields of `/proc/<pid>/stat` after the command name, from the state on.
#[cfg(target_os = "linux")]
fn stat_fields(pid: u32) -> Option<Vec<String>> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    Some(rest.split_whitespace().map(str::to_owned).collect())
}

/// The process start time in clock ticks since boot. With the process id it
/// names one process, even after the id is used again.
fn process_start(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        stat_fields(pid)?.get(19)?.parse().ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// Sends `SIGKILL` to the command when the thread that started it ends, for
/// example when the core is killed.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn end_with_parent(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    const PR_SET_PDEATHSIG: std::ffi::c_int = 1;
    const SIGKILL: std::ffi::c_ulong = 9;
    const ESRCH: i32 = 3;
    // OS boundary: the standard library has no call for the parent-death
    // signal, so the child calls `prctl` itself.
    unsafe extern "C" {
        fn prctl(option: std::ffi::c_int, ...) -> std::ffi::c_int;
    }
    let parent = std::process::id();
    // SAFETY: the closure runs in the child between fork and exec. It calls
    // only `prctl` and `getppid`, which are async-signal-safe, and it does not
    // allocate or take a lock.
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
