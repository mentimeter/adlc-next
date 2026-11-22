//! Optional OpenCode session data for the dashboard. Reads the service registration
//! file and asks a loopback server; it never starts a server or reads its database.
//! Every failure leaves the data unknown: this module must not stop the dashboard.
use super::Row;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{ErrorKind, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_REGISTRATION: u64 = 64 * 1024;
const MAX_RESPONSE: usize = 1024 * 1024;
pub const MAX_SESSIONS: usize = 64;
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

/// The distinct, safe `session.open` ids of `rows`, in row order, capped at [`MAX_SESSIONS`].
pub fn session_ids(rows: &[Row]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for row in rows {
        let id = &row.session.open;
        if valid_session_id(id) && !ids.contains(id) {
            if ids.len() == MAX_SESSIONS {
                break;
            }
            ids.push(id.clone());
        }
    }
    ids
}

/// Ask `source` about each id. A server that knows none of the asked sessions may
/// serve another profile, so its not-found replies do not mark sessions gone.
pub fn fetch(ids: &[String], source: &mut dyn Source) -> BTreeMap<String, SessionData> {
    let mut found: BTreeMap<String, SessionData> = ids
        .iter()
        .map(|id| (id.clone(), source.session(id)))
        .collect();
    if !found.values().any(|data| data.gone == Some(false)) {
        for data in found.values_mut() {
            data.gone = None;
        }
    }
    found
}

/// Copy known session data onto the rows that open those sessions.
pub fn apply(rows: &mut [Row], data: &BTreeMap<String, SessionData>) {
    for row in rows {
        if let Some(data) = data.get(&row.session.open) {
            row.session.gone = data.gone;
            row.session.busy = data.busy;
            row.session.cost = data.cost;
        }
    }
}

/// Fill `session.gone`, `session.busy` and `session.cost` for each row from `source`.
pub fn enrich(rows: &mut [Row], source: &mut dyn Source) {
    let data = fetch(&session_ids(rows), source);
    apply(rows, &data);
}

/// Discover the default server and ask it about `ids`. `None` means no server.
pub fn load(ids: &[String]) -> Option<BTreeMap<String, SessionData>> {
    let mut server = Server::discover()?;
    Some(fetch(ids, &mut server))
}

/// The live view's last known session data. A reply with nothing known keeps the
/// previous value, so one slow refresh does not blank the column. No server
/// clears everything.
#[derive(Debug, Default)]
pub struct Known(BTreeMap<String, SessionData>);

impl Known {
    pub fn update(&mut self, result: Option<BTreeMap<String, SessionData>>) {
        let Some(result) = result else {
            self.0.clear();
            return;
        };
        let mut next = BTreeMap::new();
        for (id, data) in result {
            let keep = data == SessionData::default();
            let value = match self.0.remove(&id) {
                Some(old) if keep => old,
                _ => data,
            };
            next.insert(id, value);
        }
        self.0 = next;
    }

    pub fn apply(&self, rows: &mut [Row]) {
        apply(rows, &self.0);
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
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// Parse the registration JSON. Only loopback `http` URLs with a numeric port pass,
/// so the password never leaves the machine and no name lookup happens.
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
    let (host, port) = authority.rsplit_once(':')?;
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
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
    ip.is_loopback().then(|| Registration {
        addr: SocketAddr::new(ip, port),
        pid,
        password,
    })
}

/// Read the registration file without following a link, blocking on a FIFO, or
/// reading more than the size limit.
fn read_registration(path: &Path) -> Option<String> {
    let link = std::fs::symlink_metadata(path).ok()?;
    if !link.file_type().is_file() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_REGISTRATION {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_REGISTRATION + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_REGISTRATION).then_some(text)
}

/// A stale file can name a port that another program now holds. Where the system
/// shows processes as files, the registered process must still exist.
fn process_alive(pid: u64) -> bool {
    let proc = Path::new("/proc");
    !proc.join("self").exists() || proc.join(pid.to_string()).exists()
}

/// A discovered, compatible OpenCode server.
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
        let registration = parse_registration(&read_registration(path)?)?;
        if !process_alive(registration.pid) {
            return None;
        }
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
        let deadline = self
            .deadline
            .min(Instant::now().checked_add(REQUEST_TIMEOUT)?);
        let left = |deadline: Instant| {
            deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
        };
        let mut stream =
            TcpStream::connect_timeout(&self.registration.addr, left(deadline)?).ok()?;
        stream.set_write_timeout(left(deadline)).ok()?;
        let mut request = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n",
            self.registration.addr
        );
        if let Some(password) = &self.registration.password {
            request.push_str("Authorization: Basic ");
            request.push_str(&base64(format!("opencode:{password}").as_bytes()));
            request.push_str("\r\n");
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).ok()?;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 16 * 1024];
        loop {
            if let Some(Complete(reply)) = parse(&raw) {
                return Some(reply);
            }
            let time = left(deadline)?;
            stream.set_read_timeout(Some(time)).ok()?;
            match stream.read(&mut buffer) {
                Ok(0) => return parse_response(&raw),
                Ok(n) => {
                    raw.extend_from_slice(&buffer[..n]);
                    if raw.len() > MAX_RESPONSE {
                        return None;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
    }
}

impl Source for Server {
    fn session(&mut self, id: &str) -> SessionData {
        if !valid_session_id(id) {
            return SessionData::default();
        }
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

struct Complete((u16, Vec<u8>));

/// `Some` once a framed message is whole; `None` while more bytes are needed, or
/// when the message has no framing and ends when the server closes.
fn parse(raw: &[u8]) -> Option<Complete> {
    let (status, framing, body) = head(raw)?;
    match framing {
        Framing::Chunked => dechunk(body).map(|b| Complete((status, b))),
        Framing::Length(n) if body.len() >= n => Some(Complete((status, body[..n].to_vec()))),
        _ => None,
    }
}

enum Framing {
    Chunked,
    Length(usize),
    Close,
}

/// Split off the final response head, skipping interim 1xx responses.
fn head(mut raw: &[u8]) -> Option<(u16, Framing, &[u8])> {
    loop {
        let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
        let text = std::str::from_utf8(&raw[..end]).ok()?;
        let body = &raw[end + 4..];
        let mut lines = text.split("\r\n");
        let mut parts = lines.next()?.splitn(3, ' ');
        if !parts.next()?.starts_with("HTTP/1.") {
            return None;
        }
        let status = parts.next()?;
        if status.len() != 3 || !status.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let status: u16 = status.parse().ok()?;
        if (100..200).contains(&status) {
            raw = body;
            continue;
        }
        let mut chunked = false;
        let mut length: Option<usize> = None;
        for line in lines {
            let (name, value) = line.split_once(':')?;
            let value = value.trim();
            if name.eq_ignore_ascii_case("transfer-encoding") {
                if !value.eq_ignore_ascii_case("chunked") {
                    return None;
                }
                chunked = true;
            } else if name.eq_ignore_ascii_case("content-length") {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let n: usize = value.parse().ok()?;
                if length.is_some_and(|old| old != n) {
                    return None;
                }
                length = Some(n);
            }
        }
        let framing = match (chunked, length) {
            (true, _) => Framing::Chunked,
            (false, Some(n)) => Framing::Length(n),
            (false, None) => Framing::Close,
        };
        return Some((status, framing, body));
    }
}

/// Parse a whole HTTP/1.x response, read until the server closed the connection.
pub fn parse_response(raw: &[u8]) -> Option<(u16, Vec<u8>)> {
    if let Some(Complete(reply)) = parse(raw) {
        return Some(reply);
    }
    match head(raw)? {
        (status, Framing::Close, body) => Some((status, body.to_vec())),
        _ => None,
    }
}

fn dechunk(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line = body.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&body[..line]).ok()?;
        let size = size.split(';').next()?.trim();
        if size.is_empty() || !size.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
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
        body = &body[end..];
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

    #[test]
    fn debug_hides_the_password() {
        let secret = format!("pw-{}", std::process::id());
        let text = format!(r#"{{"url":"http://127.0.0.1:4096","pid":1,"password":"{secret}"}}"#);
        let registration = parse_registration(&text).unwrap();
        let shown = format!("{registration:?}");
        assert!(
            !shown.contains(&secret) && shown.contains("redacted"),
            "{shown}"
        );
    }
}
