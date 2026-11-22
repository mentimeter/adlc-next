//! Session cost from a running OpenCode server, for the dashboard. Best effort:
//! every failure means "unknown" and never stops the dashboard.
use super::Row;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_SESSIONS: usize = 64;
const MAX_REPLY: u64 = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_millis(500);
const TOTAL_BUDGET: Duration = Duration::from_millis(1500);

/// The distinct `session.open` ids of `rows` that are safe in a URL path.
pub fn session_ids(rows: &[Row]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for row in rows {
        let id = &row.session.open;
        let plain = id.len() <= 512
            && !id.starts_with('-')
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if plain && !id.is_empty() && !ids.contains(id) && ids.len() < MAX_SESSIONS {
            ids.push(id.clone());
        }
    }
    ids
}

pub fn apply(rows: &mut [Row], costs: &BTreeMap<String, f64>) {
    for row in rows {
        if let Some(cost) = costs.get(&row.session.open) {
            row.session.cost = Some(*cost);
        }
    }
}

/// Costs of the sessions the server answered for. `None` means no usable server.
pub fn load(ids: &[String]) -> Option<BTreeMap<String, f64>> {
    let path = registration_path(
        std::env::var("XDG_STATE_HOME").ok().as_deref(),
        std::env::var_os("HOME").map(PathBuf::from).as_deref(),
    )?;
    load_at(&path, ids)
}

pub fn load_at(path: &Path, ids: &[String]) -> Option<BTreeMap<String, f64>> {
    let mut server = Server::discover_at(path)?;
    Some(
        ids.iter()
            .filter_map(|id| Some((id.clone(), server.cost(id)?)))
            .collect(),
    )
}

/// The default OpenCode registration file. An empty `XDG_STATE_HOME` counts as unset.
pub fn registration_path(xdg_state_home: Option<&str>, home: Option<&Path>) -> Option<PathBuf> {
    match xdg_state_home.filter(|s| !s.is_empty()) {
        Some(state) if Path::new(state).is_absolute() => Some(Path::new(state).into()),
        Some(_) => None,
        None => home.map(|h| h.join(".local").join("state")),
    }
    .map(|state| state.join("opencode").join("service.json"))
}

#[derive(Clone, PartialEq)]
pub struct Registration {
    pub addr: SocketAddr,
    pub pid: u64,
    pub password: Option<String>,
}

impl std::fmt::Debug for Registration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registration")
            .field("addr", &self.addr)
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// Only loopback `http` URLs with a numeric port pass, so the password never
/// leaves the machine and no name lookup happens.
pub fn parse_registration(text: &str) -> Option<Registration> {
    let value: Value = serde_json::from_str(text).ok()?;
    let rest = value["url"].as_str()?.strip_prefix("http://")?;
    let (host, port) = rest.strip_suffix('/').unwrap_or(rest).rsplit_once(':')?;
    if port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = port.parse().ok().filter(|p| *p > 0)?;
    let ip: IpAddr = if host == "localhost" {
        Ipv4Addr::LOCALHOST.into()
    } else if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        IpAddr::V6(v6.parse().ok()?)
    } else {
        IpAddr::V4(host.parse().ok()?)
    };
    let password = match &value["password"] {
        Value::Null => None,
        Value::String(s) if !s.chars().any(char::is_control) => Some(s.clone()),
        _ => return None,
    };
    let pid = value["pid"].as_u64().filter(|pid| *pid > 0)?;
    ip.is_loopback().then(|| Registration {
        addr: SocketAddr::new(ip, port),
        pid,
        password,
    })
}

/// A regular file only: a link or a FIFO is refused, and a big file is not read.
fn read_registration(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    (meta.file_type().is_file() && meta.len() <= 64 * 1024)
        .then(|| std::fs::read_to_string(path).ok())?
}

pub struct Server {
    registration: Registration,
    deadline: Instant,
}

impl Server {
    /// `None` when there is no registration file, no live process or no matching server.
    pub fn discover_at(path: &Path) -> Option<Self> {
        let registration = parse_registration(&read_registration(path)?)?;
        // A stale file can name a port that another program now holds.
        let proc = Path::new("/proc");
        if proc.join("self").exists() && !proc.join(registration.pid.to_string()).exists() {
            return None;
        }
        let server = Self {
            registration,
            deadline: Instant::now() + TOTAL_BUDGET,
        };
        let info = server.get("/api/info")?;
        (info["version"].is_string() && info["pid"].as_u64() == Some(server.registration.pid))
            .then_some(server)
    }

    fn cost(&mut self, id: &str) -> Option<f64> {
        let session = self.get(&format!("/api/session/{id}"))?;
        session["data"]["cost"]
            .as_f64()
            .filter(|c| c.is_finite() && *c >= 0.0)
    }

    /// The JSON body of a 200 reply. The password goes to curl on stdin, not argv.
    fn get(&self, path: &str) -> Option<Value> {
        let limit = self
            .deadline
            .checked_duration_since(Instant::now())?
            .min(REQUEST_TIMEOUT);
        if limit.is_zero() {
            return None;
        }
        let mut child = Command::new(adlc_models::curl_program())
            .args(["--disable", "--silent", "--globoff", "--noproxy", "*"])
            .args([
                "--proto",
                "=http",
                "--max-time",
                &limit.as_secs_f64().to_string(),
            ])
            .args(["--write-out", "\n%{http_code}", "--config", "-", "--url"])
            .arg(format!("http://{}{path}", self.registration.addr))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdin = child.stdin.take()?;
        if let Some(password) = &self.registration.password {
            let escaped = password.replace('\\', "\\\\").replace('"', "\\\"");
            let _ = writeln!(stdin, "user = \"opencode:{escaped}\"");
        }
        drop(stdin);
        let mut out = Vec::new();
        let read = child
            .stdout
            .take()?
            .take(MAX_REPLY + 1)
            .read_to_end(&mut out);
        let _ = child.kill();
        let _ = child.wait();
        read.ok()?;
        let text = String::from_utf8(out).ok()?;
        let (body, status) = text.rsplit_once('\n')?;
        (status == "200" && text.len() as u64 <= MAX_REPLY)
            .then(|| serde_json::from_str(body).ok())?
    }
}
