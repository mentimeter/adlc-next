//! TCP listeners that a run may leave behind (contract §6, "The run end: local servers").
//! The core reports a listener whose process works inside the run's worktree, such as a dev
//! server that the agent started. It never names the calling adlc-next process, which can hold
//! a TCP listener of its own. It never stops one.
use std::path::{Path, PathBuf};

/// The most listeners that the run end names.
pub const MAX_NAMED: usize = 5;

/// One process that listens on a TCP port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listener {
    pub port: u16,
    pub pid: u32,
    /// The program name, such as `node`.
    pub command: String,
    /// The working directory of the process.
    pub cwd: PathBuf,
}

/// The listeners whose working directory is `root` or a folder below it, once per process and
/// port, in port order. It leaves out the process `caller`, which is the core itself.
pub fn inside(root: &Path, caller: u32, listeners: Vec<Listener>) -> Vec<Listener> {
    let mut found: Vec<Listener> = listeners
        .into_iter()
        .filter(|listener| listener.pid != caller && listener.cwd.starts_with(root))
        .collect();
    found.sort_by_key(|listener| (listener.port, listener.pid));
    found.dedup_by_key(|listener| (listener.port, listener.pid));
    found
}

/// The listeners that work inside the worktree at `top`, other than this process. Empty on a
/// system that the core cannot read, or outside Linux and macOS.
pub fn in_worktree(top: &Path) -> Vec<Listener> {
    let root = std::fs::canonicalize(top).unwrap_or_else(|_| top.to_path_buf());
    inside(&root, std::process::id(), all())
}

/// The run-end sentence that names the listeners in the worktree, or `None`.
pub fn sentence(top: &Path) -> Option<String> {
    let found = in_worktree(top);
    if found.is_empty() {
        return None;
    }
    let named: Vec<String> = found
        .iter()
        .take(MAX_NAMED)
        .map(|l| format!("port {} ({}, pid {})", l.port, l.command, l.pid))
        .collect();
    let more = match found.len().saturating_sub(MAX_NAMED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    Some(format!(
        " Then tell the owner that these processes started in the run's worktree still listen: {}{more}. The core did not stop them; the owner decides.",
        named.join(", ")
    ))
}

/// Every TCP listener that the core can read.
pub fn all() -> Vec<Listener> {
    #[cfg(target_os = "linux")]
    {
        linux::all()
    }
    #[cfg(target_os = "macos")]
    {
        macos::all()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Listener;
    use std::collections::BTreeMap;

    /// The socket inodes in state LISTEN, with their ports, from `/proc/net/tcp` and `tcp6`.
    fn listening_sockets() -> BTreeMap<u64, u16> {
        let mut sockets = BTreeMap::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            let Ok(text) = std::fs::read_to_string(table) else {
                continue;
            };
            for line in text.lines().skip(1) {
                let fields: Vec<&str> = line.split_whitespace().collect();
                // `0A` is TCP_LISTEN.
                if fields.len() < 10 || fields[3] != "0A" {
                    continue;
                }
                let port = fields[1]
                    .rsplit_once(':')
                    .and_then(|(_, port)| u16::from_str_radix(port, 16).ok());
                if let (Some(port), Ok(inode)) = (port, fields[9].parse::<u64>()) {
                    sockets.insert(inode, port);
                }
            }
        }
        sockets
    }

    pub(super) fn all() -> Vec<Listener> {
        let sockets = listening_sockets();
        if sockets.is_empty() {
            return Vec::new();
        }
        let Ok(processes) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for process in processes.flatten() {
            let Some(pid) = process
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let dir = process.path();
            // A process of another user hides its descriptors; skip it.
            let Ok(fds) = std::fs::read_dir(dir.join("fd")) else {
                continue;
            };
            let ports: Vec<u16> = fds
                .flatten()
                .filter_map(|fd| std::fs::read_link(fd.path()).ok())
                .filter_map(|target| {
                    let target = target.to_str()?;
                    let inode = target.strip_prefix("socket:[")?.strip_suffix(']')?;
                    sockets.get(&inode.parse::<u64>().ok()?).copied()
                })
                .collect();
            if ports.is_empty() {
                continue;
            }
            let Ok(cwd) = std::fs::read_link(dir.join("cwd")) else {
                continue;
            };
            let command = std::fs::read_to_string(dir.join("comm"))
                .map(|text| text.trim().to_string())
                .unwrap_or_default();
            for port in ports {
                found.push(Listener {
                    port,
                    pid,
                    command: command.clone(),
                    cwd: cwd.clone(),
                });
            }
        }
        found
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::Listener;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::process::Command;

    /// The system `lsof`, by its fixed path, so a `PATH` entry cannot replace it.
    const LSOF: &str = "/usr/sbin/lsof";

    fn lsof(args: &[&str]) -> Option<String> {
        let output = Command::new(LSOF)
            .args(args)
            .env_clear()
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        String::from_utf8(output.stdout).ok()
    }

    pub(super) fn all() -> Vec<Listener> {
        // `-F pcn`: one field per line, `p` the pid, `c` the command, `n` the address.
        let Some(text) = lsof(&["-w", "-nP", "-iTCP", "-sTCP:LISTEN", "-Fpcn"]) else {
            return Vec::new();
        };
        let mut sockets: Vec<(u32, String, u16)> = Vec::new();
        let (mut pid, mut command) = (None, String::new());
        for line in text.lines() {
            match line.split_at_checked(1) {
                Some(("p", value)) => pid = value.parse::<u32>().ok(),
                Some(("c", value)) => command = value.to_string(),
                Some(("n", value)) => {
                    let port = value.rsplit_once(':').and_then(|(_, p)| p.parse().ok());
                    if let (Some(pid), Some(port)) = (pid, port) {
                        sockets.push((pid, command.clone(), port));
                    }
                }
                _ => {}
            }
        }
        if sockets.is_empty() {
            return Vec::new();
        }
        let mut pids: Vec<String> = sockets.iter().map(|(pid, ..)| pid.to_string()).collect();
        pids.sort();
        pids.dedup();
        let Some(text) = lsof(&["-w", "-a", "-d", "cwd", "-p", &pids.join(","), "-Fpn"]) else {
            return Vec::new();
        };
        let mut cwds: BTreeMap<u32, PathBuf> = BTreeMap::new();
        let mut pid = None;
        for line in text.lines() {
            match line.split_at_checked(1) {
                Some(("p", value)) => pid = value.parse::<u32>().ok(),
                Some(("n", value)) => {
                    if let Some(pid) = pid {
                        cwds.insert(pid, PathBuf::from(value));
                    }
                }
                _ => {}
            }
        }
        sockets
            .into_iter()
            .filter_map(|(pid, command, port)| {
                Some(Listener {
                    port,
                    pid,
                    command,
                    cwd: cwds.get(&pid)?.clone(),
                })
            })
            .collect()
    }
}
