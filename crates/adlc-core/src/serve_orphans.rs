//! The `serve-orphans:` line of `doctor`: `adlc-next serve` processes whose parent process is gone.
//!
//! A harness plugin starts `serve` and keeps its input open. When the harness ends but `serve` does not, the process
//! stays and holds memory and CPU. Doctor lists the processes of the machine and names such processes.

use std::time::Duration;

/// One process of the machine, as doctor reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    /// The command words. Where the system gives one command text, the words are split at spaces.
    pub args: Vec<String>,
}

/// How long doctor waits for the process list.
const LIST_LIMIT: Duration = Duration::from_secs(5);

/// True when the process runs `adlc-next serve`.
fn is_serve(process: &Process) -> bool {
    let Some(program) = process.args.first() else {
        return false;
    };
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    name == "adlc-next" && process.args.get(1).is_some_and(|verb| verb == "serve")
}

/// The ids of the `serve` processes whose parent process is gone, in id order.
///
/// The parent is gone when the parent id is 1, the system's first process that adopts orphans, or when no process
/// in the list has the parent id. Process 1 itself is never an orphan.
pub fn orphans(processes: &[Process]) -> Vec<u32> {
    let mut found: Vec<u32> = processes
        .iter()
        .filter(|process| process.pid != 1 && is_serve(process))
        .filter(|process| {
            process.ppid == 1 || !processes.iter().any(|other| other.pid == process.ppid)
        })
        .map(|process| process.pid)
        .collect();
    found.sort_unstable();
    found
}

/// The `serve-orphans:` line for a process list, or for the reason that doctor cannot read one.
pub fn line(processes: Result<&[Process], &str>) -> String {
    let processes = match processes {
        Ok(processes) => processes,
        Err(why) => {
            return format!(
                "serve-orphans: unknown: doctor cannot list the processes of this machine ({why}), so it cannot tell whether an adlc-next serve process outlived its harness"
            );
        }
    };
    let found = orphans(processes);
    if found.is_empty() {
        return "serve-orphans: none (no adlc-next serve process whose parent process is gone)"
            .into();
    }
    let ids: Vec<String> = found.iter().map(u32::to_string).collect();
    let (noun, them) = if found.len() == 1 {
        ("process has", "it")
    } else {
        ("processes have", "them")
    };
    format!(
        "serve-orphans: warning: {} adlc-next serve {noun} no parent process, so no harness uses {them}: {}. They hold memory and CPU and can slow the hooks. Fix: kill {}",
        found.len(),
        ids.join(", "),
        ids.join(" ")
    )
}

/// Reads `ps` output with the columns `pid=,ppid=,command=`.
pub fn parse_ps(text: &str) -> Vec<Process> {
    text.lines()
        .filter_map(|row| {
            let mut words = row.split_whitespace();
            let pid = words.next()?.parse().ok()?;
            let ppid = words.next()?.parse().ok()?;
            Some(Process {
                pid,
                ppid,
                args: words.map(str::to_owned).collect(),
            })
        })
        .collect()
}

/// The processes of this machine. On Linux doctor reads `/proc`; on other Unix systems it runs `/bin/ps`.
pub fn list() -> Result<Vec<Process>, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    // A stalled list must not stop doctor, so the read runs on its own thread.
    std::thread::spawn(move || {
        let _ = sender.send(read_processes());
    });
    receiver
        .recv_timeout(LIST_LIMIT)
        .unwrap_or_else(|_| Err(format!("no answer within {} seconds", LIST_LIMIT.as_secs())))
}

#[cfg(target_os = "linux")]
fn read_processes() -> Result<Vec<Process>, String> {
    let entries = std::fs::read_dir("/proc").map_err(|error| format!("/proc: {error}"))?;
    let mut processes = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        // A process can end while doctor reads it; doctor then skips it.
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some(ppid) = stat_parent(&stat) else {
            continue;
        };
        let args = std::fs::read(entry.path().join("cmdline"))
            .map(|bytes| {
                bytes
                    .split(|byte| *byte == 0)
                    .filter(|word| !word.is_empty())
                    .map(|word| String::from_utf8_lossy(word).into_owned())
                    .collect()
            })
            .unwrap_or_default();
        processes.push(Process { pid, ppid, args });
    }
    Ok(processes)
}

/// The parent id in `/proc/<pid>/stat`. The command name in parentheses can hold spaces and parentheses, so the
/// fields are read after the last `)`.
#[cfg(target_os = "linux")]
fn stat_parent(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(all(unix, not(target_os = "linux")))]
fn read_processes() -> Result<Vec<Process>, String> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pid=,ppid=,command="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("/bin/ps: {error}"))?;
    if !output.status.success() {
        return Err(format!("/bin/ps failed with {}", output.status));
    }
    Ok(parse_ps(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(not(unix))]
fn read_processes() -> Result<Vec<Process>, String> {
    Err("doctor reads processes only on Unix".into())
}

/// Doctor's line on this machine. Windows gets no line.
pub fn doctor_line() -> Option<String> {
    if !cfg!(unix) {
        return None;
    }
    Some(match list() {
        Ok(processes) => line(Ok(&processes)),
        Err(why) => line(Err(&why)),
    })
}
