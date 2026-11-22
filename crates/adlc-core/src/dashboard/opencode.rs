//! Optional OpenCode session data for the dashboard. Reads the service registration
//! file and asks a loopback server; it never starts a server or reads its database.
use super::Row;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_REGISTRATION: u64 = 64 * 1024;
const MAX_RESPONSE: u64 = 1024 * 1024;
const MAX_SESSIONS: usize = 64;
const MAX_SESSION_ID: usize = 512;
const REQUEST_TIMEOUT: Duration = Duration::from_millis(500);
const TOTAL_BUDGET: Duration = Duration::from_millis(1500);

/// What OpenCode reports for one session. `None` fields stay unknown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionData {
    pub gone: Option<bool>,
    pub busy: Option<bool>,
    pub cost: Option<f64>,
}

/// A source of session data. Tests supply a fake; the CLI uses [`Server`].
pub trait Source {
    fn session(&mut self, id: &str) -> SessionData;
}

/// Fill `session.gone`, `session.busy` and `session.cost` for each row from `source`.
/// Rows without an open session, and sessions over the per-refresh cap, stay unknown.
pub fn enrich(rows: &mut [Row], source: &mut dyn Source) {
    let mut seen: BTreeMap<String, SessionData> = BTreeMap::new();
    for row in rows.iter_mut() {
        let id = row.session.open.clone();
        if !valid_session_id(&id) {
            continue;
        }
        let data = match seen.get(&id) {
            Some(data) => data.clone(),
            None if seen.len() < MAX_SESSIONS => {
                let data = source.session(&id);
                seen.insert(id, data.clone());
                data
            }
            None => continue,
        };
        row.session.gone = data.gone;
        row.session.busy = data.busy;
        row.session.cost = data.cost;
    }
}

/// Session ids go into a URL path unescaped, so only plain id characters pass.
pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_SESSION_ID
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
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

#[derive(Debug, Clone, PartialEq)]
pub struct Registration {
    pub addr: SocketAddr,
    pub host: String,
    pub pid: u64,
    pub password: Option<String>,
}

/// Parse the registration JSON. Only loopback `http` URLs pass, so the password
/// never leaves the machine.
pub fn parse_registration(text: &str) -> Option<Registration> {
    let value: Value = serde_json::from_str(text).ok()?;
    let url = value["url"].as_str()?;
    let pid = value["pid"].as_u64().filter(|pid| *pid > 0)?;
    let password = match &value["password"] {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        _ => return None,
    };
    let rest = url.strip_prefix("http://")?;
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.contains(['/', '?', '#', '@']) {
        return None;
    }
    let (host, port) = authority.rsplit_once(':')?;
    let port: u16 = port.parse().ok().filter(|p| *p > 0)?;
    let ip: std::net::IpAddr = match host {
        "localhost" => std::net::Ipv4Addr::LOCALHOST.into(),
        _ => host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host)
            .parse()
            .ok()?,
    };
    if !ip.is_loopback() {
        return None;
    }
    Some(Registration {
        addr: SocketAddr::new(ip, port),
        host: authority.to_owned(),
        pid,
        password,
    })
}

/// A discovered, compatible OpenCode server. Every failure leaves data unknown.
pub struct Server {
    registration: Registration,
    deadline: Instant,
}

impl Server {
    /// Discover a running server from the default registration file. Returns
    /// `None` when there is no file, no server, or an incompatible server.
    pub fn discover() -> Option<Self> {
        let path = registration_path(
            std::env::var("XDG_STATE_HOME").ok().as_deref(),
            std::env::var_os("HOME").map(PathBuf::from).as_deref(),
        )?;
        Self::discover_at(&path)
    }

    pub fn discover_at(path: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        if !metadata.file_type().is_file() || metadata.len() > MAX_REGISTRATION {
            return None;
        }
        let text = std::fs::read_to_string(path).ok()?;
        let registration = parse_registration(&text)?;
        let mut server = Self {
            registration,
            deadline: Instant::now() + TOTAL_BUDGET,
        };
        let (status, body) = server.get("/api/info")?;
        let info: Value = serde_json::from_slice(&body).ok()?;
        (status == 200
            && info["version"].is_string()
            && info["pid"].as_u64() == Some(server.registration.pid))
        .then_some(server)
    }

    fn get(&mut self, path: &str) -> Option<(u16, Vec<u8>)> {
        let left = self.deadline.checked_duration_since(Instant::now())?;
        let timeout = left.min(REQUEST_TIMEOUT);
        if timeout.is_zero() {
            return None;
        }
        let mut stream = TcpStream::connect_timeout(&self.registration.addr, timeout).ok()?;
        stream.set_read_timeout(Some(timeout)).ok()?;
        stream.set_write_timeout(Some(timeout)).ok()?;
        let mut request = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n",
            self.registration.host
        );
        if let Some(password) = &self.registration.password {
            request.push_str("Authorization: Basic ");
            request.push_str(&base64(format!("opencode:{password}").as_bytes()));
            request.push_str("\r\n");
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).ok()?;
        let mut raw = Vec::new();
        stream.take(MAX_RESPONSE + 1).read_to_end(&mut raw).ok()?;
        if raw.len() as u64 > MAX_RESPONSE {
            return None;
        }
        parse_response(&raw)
    }
}

impl Source for Server {
    fn session(&mut self, id: &str) -> SessionData {
        match self.get(&format!("/api/session/{id}")) {
            Some((status, body)) => session_data(status, &body),
            None => SessionData::default(),
        }
    }
}

/// Map a `GET /api/session/{id}` reply. Only a typed not-found reply marks a
/// session gone; any other failure stays unknown.
pub fn session_data(status: u16, body: &[u8]) -> SessionData {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return SessionData::default();
    };
    if status == 404 {
        return SessionData {
            gone: (value["_tag"] == "SessionNotFoundError").then_some(true),
            ..Default::default()
        };
    }
    if status != 200 {
        return SessionData::default();
    }
    let session = &value["data"];
    if !session.is_object() {
        return SessionData::default();
    }
    let cost = session["cost"]
        .as_f64()
        .filter(|c| c.is_finite() && *c >= 0.0);
    let busy = session["time"]["busy"].as_u64().map(|busy| {
        session["time"]["idle"]
            .as_u64()
            .is_none_or(|idle| busy > idle)
    });
    SessionData {
        gone: Some(false),
        busy,
        cost,
    }
}

/// Parse a complete HTTP/1.x response: status and body, with chunked decoding.
pub fn parse_response(raw: &[u8]) -> Option<(u16, Vec<u8>)> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..end]).ok()?;
    let body = &raw[end + 4..];
    let mut lines = head.split("\r\n");
    let status_line = lines.next()?;
    let mut parts = status_line.splitn(3, ' ');
    if !parts.next()?.starts_with("HTTP/1.") {
        return None;
    }
    let status: u16 = parts.next()?.parse().ok()?;
    let mut chunked = false;
    let mut length = None;
    for line in lines {
        let (name, value) = line.split_once(':')?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.eq_ignore_ascii_case("chunked");
        } else if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse::<usize>().ok()?);
        }
    }
    if chunked {
        return Some((status, dechunk(body)?));
    }
    match length {
        Some(n) if body.len() >= n => Some((status, body[..n].to_vec())),
        Some(_) => None,
        None => Some((status, body.to_vec())),
    }
}

fn dechunk(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line = body.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&body[..line]).ok()?;
        let size = size.split(';').next()?.trim();
        let size = usize::from_str_radix(size, 16).ok()?;
        body = &body[line + 2..];
        if size == 0 {
            return Some(out);
        }
        let end = size.checked_add(2)?;
        if body.len() < end || &body[size..end] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&body[..size]);
        body = &body[size + 2..];
    }
}

fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected);
        }
    }
}
