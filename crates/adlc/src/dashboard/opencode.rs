//! Session name and activity from a running OpenCode server, for the dashboard. Best
//! effort: every failure means "unknown" and never stops the dashboard.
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
/// The wait for one reply of a page that the owner reads in the web view.
const PATIENT_TIMEOUT: Duration = Duration::from_secs(8);
/// The biggest reply of a page that the owner reads in the web view.
const PATIENT_MAX_REPLY: u64 = 32 * 1024 * 1024;

/// The time limits of the requests to the server.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// The wait for one reply of a list or an owner action.
    pub request: Duration,
    /// The wait for all requests of one budget.
    pub total: Duration,
    /// The wait for one reply of a page that the owner reads.
    pub patient: Duration,
}

impl Limits {
    /// The limits of a release build.
    pub const PRODUCT: Self = Self {
        request: REQUEST_TIMEOUT,
        total: TOTAL_BUDGET,
        patient: PATIENT_TIMEOUT,
    };
}

#[cfg(feature = "fixture-tables")]
thread_local! {
    static TEST_LIMITS: std::cell::Cell<Option<Limits>> = const { std::cell::Cell::new(None) };
}

#[cfg(feature = "fixture-tables")]
impl Limits {
    /// Test builds: makes the requests on this thread use these limits, so a test can set a
    /// limit that no answer of its fake server reaches. Each request reads the limits when it
    /// starts. The returned guard restores the limits that were active before, also on unwind.
    pub fn install(self) -> LimitsGuard {
        LimitsGuard {
            previous: TEST_LIMITS.replace(Some(self)),
        }
    }
}

/// Restores the limits that were active before [`Limits::install`].
#[cfg(feature = "fixture-tables")]
pub struct LimitsGuard {
    previous: Option<Limits>,
}

#[cfg(feature = "fixture-tables")]
impl Drop for LimitsGuard {
    fn drop(&mut self) {
        TEST_LIMITS.set(self.previous.take());
    }
}

/// The limits that a request uses now.
fn limits() -> Limits {
    #[cfg(feature = "fixture-tables")]
    if let Some(limits) = TEST_LIMITS.get() {
        return limits;
    }
    Limits::PRODUCT
}

/// Whether `id` is safe in a URL path.
pub fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 512
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn opencode_rows(rows: &[Row]) -> impl Iterator<Item = &Row> {
    rows.iter()
        .filter(|row| row.harness != Some(crate::claude_code::HARNESS))
}

/// The distinct `session.open` ids of the OpenCode rows of `rows` that are safe in a URL path.
pub fn session_ids(rows: &[Row]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for row in opencode_rows(rows) {
        let id = &row.session.open;
        if plain_id(id) && !ids.contains(id) && ids.len() < MAX_SESSIONS {
            ids.push(id.clone());
        }
    }
    ids
}

/// The distinct `session.watch` ids of the OpenCode rows of `rows` that are safe in a URL path
/// and not in `ids`. Only the status list tells about them.
pub fn watched_ids(rows: &[Row], ids: &[String]) -> Vec<String> {
    let mut watched: Vec<String> = Vec::new();
    for id in opencode_rows(rows).flat_map(|row| &row.session.watch) {
        if plain_id(id) && !ids.contains(id) && !watched.contains(id) {
            watched.push(id.clone());
        }
    }
    watched
}

/// What the server tells about one session: each field when known.
/// `gone` comes from the session reply. `busy` comes from the status list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub title: Option<String>,
    pub gone: Option<bool>,
    pub busy: Option<bool>,
    /// Whether OpenChamber has used the session: it keeps its own notes in the session's
    /// `metadata.openchamber`.
    pub openchamber: Option<bool>,
}

impl Info {
    fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.gone.is_none()
            && self.busy.is_none()
            && self.openchamber.is_none()
    }
}

/// Copy the known `gone` and `busy` of each session to its rows. Unknown fields stay as they are.
/// A row is busy when its open session or one of its watched sessions is busy.
pub fn apply(rows: &mut [Row], infos: &BTreeMap<String, Info>) {
    for row in rows {
        let own = infos.get(&row.session.open);
        if let Some(info) = own {
            row.session.gone = info.gone.or(row.session.gone);
        }
        let mut busy = own.and_then(|info| info.busy);
        for id in &row.session.watch {
            match infos.get(id).and_then(|info| info.busy) {
                Some(true) => busy = Some(true),
                Some(false) if busy.is_none() => busy = Some(false),
                _ => {}
            }
        }
        row.session.busy = busy.or(row.session.busy);
        // A busy session works, even when its run log has been quiet for a while.
        if row.session.busy == Some(true) {
            row.state = row.state.active();
            row.group = row.state.group();
        }
    }
}

/// The session names in `infos`, keyed by session id.
pub fn titles(infos: &BTreeMap<String, Info>) -> BTreeMap<String, String> {
    infos
        .iter()
        .filter_map(|(id, info)| Some((id.clone(), info.title.clone()?)))
        .collect()
}

/// The default registration file from the environment.
pub fn default_registration() -> Option<PathBuf> {
    registration_path(
        std::env::var("XDG_STATE_HOME").ok().as_deref(),
        std::env::var_os("HOME").map(PathBuf::from).as_deref(),
    )
}

/// What the server told about each session in `ids`, and the `busy` of each session in
/// `watched`. `None` means no usable server.
pub fn load(ids: &[String], watched: &[String]) -> Option<BTreeMap<String, Info>> {
    load_watching_at(&default_registration()?, ids, watched)
}

/// [`load_watching_at`] with no watched sessions.
pub fn load_info_at(path: &Path, ids: &[String]) -> Option<BTreeMap<String, Info>> {
    load_watching_at(path, ids, &[])
}

/// One request per session of `ids` gives its name and `gone`. One status request gives `busy`
/// of the sessions of `ids` and `watched`.
pub fn load_watching_at(
    path: &Path,
    ids: &[String],
    watched: &[String],
) -> Option<BTreeMap<String, Info>> {
    let mut server = Server::discover_at(path)?;
    let mut infos: BTreeMap<String, Info> = ids
        .iter()
        .filter_map(|id| Some((id.clone(), server.info(id)?)))
        .collect();
    if !(ids.is_empty() && watched.is_empty())
        && let Some(statuses) = server.statuses()
    {
        for id in ids.iter().chain(watched) {
            if let Some(busy) = busy(&statuses, id) {
                infos.entry(id.clone()).or_default().busy = Some(busy);
            }
        }
    }
    infos.retain(|_, info| !info.is_empty());
    Some(infos)
}

/// `busy` of one session in a `GET /session/status` reply. A session without an entry, or
/// with an unknown type, is unknown.
pub fn busy(statuses: &Value, id: &str) -> Option<bool> {
    match statuses.get(id)?.get("type")?.as_str()? {
        "busy" | "retry" => Some(true),
        "idle" => Some(false),
        _ => None,
    }
}

/// `true` only for a 404 reply that names a missing session.
fn names_missing_session(body: &Value) -> bool {
    body["_tag"] == "SessionNotFoundError" || body["name"] == "NotFoundError"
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

/// Whether process `pid` holds a listening TCP socket on `port`. `None` where the system
/// cannot tell. On Linux it matches the socket inodes in `/proc/<pid>/fd` against the
/// listening sockets in `/proc/<pid>/net/tcp` and `tcp6`. A process that this user cannot
/// read counts as not listening.
pub fn owns_listener(pid: u64, port: u16) -> Option<bool> {
    if !cfg!(target_os = "linux") || !Path::new("/proc/self/net/tcp").exists() {
        return None;
    }
    let proc = Path::new("/proc").join(pid.to_string());
    let Ok(entries) = std::fs::read_dir(proc.join("fd")) else {
        return Some(false);
    };
    let sockets: std::collections::BTreeSet<String> = entries
        .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
        .filter_map(|target| {
            let target = target.to_str()?;
            Some(
                target
                    .strip_prefix("socket:[")?
                    .strip_suffix(']')?
                    .to_owned(),
            )
        })
        .collect();
    let listening = |table: &str| {
        std::fs::read_to_string(proc.join("net").join(table))
            .unwrap_or_default()
            .lines()
            .skip(1)
            .any(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                let local_port = fields
                    .get(1)
                    .and_then(|local| local.rsplit_once(':'))
                    .and_then(|(_, hex)| u16::from_str_radix(hex, 16).ok());
                // State 0A is LISTEN; field 9 is the socket inode.
                local_port == Some(port)
                    && fields.get(3) == Some(&"0A")
                    && fields.get(9).is_some_and(|inode| sockets.contains(*inode))
            })
    };
    Some(listening("tcp") || listening("tcp6"))
}

/// The most pages of 50 messages that an export reads.
const EXPORT_PAGES: usize = 200;

/// `text` as a quoted value of a curl config file: backslash and quote escaped, and line
/// ends written as escapes.
fn config_string(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// `text` percent-encoded for a URL query value.
fn query_value(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// The server of the default registration file, with a fresh budget.
pub fn server() -> Option<Server> {
    Server::discover_at(&default_registration()?)
}

pub struct Server {
    registration: Registration,
    deadline: Instant,
    /// Whether it waits longer and reads bigger replies, for a page that the owner reads.
    patient: bool,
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
        let mut server = Self {
            registration,
            deadline: adlc_base::clock::now() + limits().total,
            patient: false,
        };
        // The first probe carries no password: the port may now belong to another program.
        let password = server.registration.password.take();
        let (status, mut info) = server.get("/api/info")?;
        if status != 200 && !(status == 401 && password.is_some()) {
            return None;
        }
        // Any program on the port can answer, and can copy the registered pid into its reply.
        // So the password goes only to the registered process, where the system can tell which
        // process listens on the port.
        if password.is_some()
            && owns_listener(server.registration.pid, server.registration.addr.port())
                == Some(false)
        {
            return None;
        }
        server.registration.password = password;
        if status == 401 {
            info = server.get_ok("/api/info")?;
        }
        (info["version"].is_string() && info["pid"].as_u64() == Some(server.registration.pid))
            .then_some(server)
    }

    fn info(&mut self, id: &str) -> Option<Info> {
        let (status, session) = self.get(&format!("/api/session/{id}"))?;
        if status == 404 && names_missing_session(&session) {
            return Some(Info {
                gone: Some(true),
                ..Info::default()
            });
        }
        if status != 200 {
            return None;
        }
        let data = session.get("data").filter(|data| data.is_object())?;
        Some(Info {
            title: data["title"]
                .as_str()
                .map(|title| super::width::clean(title).trim().to_owned())
                .filter(|title| !title.is_empty()),
            gone: Some(false),
            busy: None,
            openchamber: data["metadata"]["openchamber"].is_object().then_some(true),
        })
    }

    /// The last messages of session `id`, for the Chat section. A small page keeps the reply
    /// under [`MAX_REPLY`].
    pub fn chat(&self, id: &str, request: &str) -> Option<super::chat::Chat> {
        if !plain_id(id) {
            return None;
        }
        let reply = self.get_ok(&format!("/api/session/{id}/message?limit=12&order=desc"))?;
        super::chat::from_opencode(&reply, true, request)
    }

    /// The session record and all its messages, for an export. Pages of messages come oldest
    /// first until the server names no next page or [`EXPORT_PAGES`] pages have come. Each
    /// request gets a fresh budget: the owner asked for the export and waits for it.
    pub fn export(&mut self, id: &str) -> Result<Value, String> {
        if !plain_id(id) {
            return Err("The session id is not safe to send.".into());
        }
        self.renew();
        let session = self
            .get_ok(&format!("/api/session/{id}"))
            .ok_or("The OpenCode server did not return the session.")?;
        let mut messages = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..EXPORT_PAGES {
            // The cursor holds the order and direction; the server refuses `order` with it.
            let path = match &cursor {
                Some(cursor) => format!(
                    "/api/session/{id}/message?limit=50&cursor={}",
                    query_value(cursor)
                ),
                None => format!("/api/session/{id}/message?limit=50&order=asc"),
            };
            self.renew();
            let page = self
                .get_ok(&path)
                .ok_or("The OpenCode server did not return the messages.")?;
            messages.extend(page["data"].as_array().cloned().unwrap_or_default());
            cursor = page["cursor"]["next"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(
            serde_json::json!({"session": session.get("data").cloned().unwrap_or(session), "messages": messages}),
        )
    }

    /// Post `text` to session `id` as the owner's message. It waits in the queue while the
    /// session works.
    pub fn prompt(&self, id: &str, text: &str) -> Result<(), String> {
        if !plain_id(id) {
            return Err("the session id is not safe to send".into());
        }
        let body = serde_json::json!({"text": text, "delivery": "queue"}).to_string();
        match self.send("POST", &format!("/api/session/{id}/prompt"), Some(&body)) {
            Some((200..=299, _)) => Ok(()),
            Some((409, _)) => Err("the session is busy with another prompt".into()),
            Some((status, _)) => Err(format!("the OpenCode server answered {status}")),
            None => Err("the OpenCode server did not answer".into()),
        }
    }

    /// Start a new session in `directory` and run `/adlc-next <text>` in it. Returns the new
    /// session's id.
    pub fn start_request(&mut self, directory: &Path, text: &str) -> Result<String, String> {
        let directory = directory
            .to_str()
            .ok_or("the repository path is not plain text")?;
        let body = serde_json::json!({"location": {"directory": directory}}).to_string();
        let id = match self.send("POST", "/api/session", Some(&body)) {
            Some((200..=299, reply)) => reply["data"]["id"]
                .as_str()
                .filter(|id| plain_id(id))
                .map(str::to_owned)
                .ok_or("the OpenCode server returned no usable session id")?,
            Some((status, _)) => {
                return Err(format!(
                    "the OpenCode server answered {status} to the new session"
                ));
            }
            None => return Err("the OpenCode server did not answer".into()),
        };
        self.renew();
        let body =
            serde_json::json!({"command": "adlc-next", "arguments": text, "delivery": "queue"})
                .to_string();
        match self.send("POST", &format!("/api/session/{id}/command"), Some(&body)) {
            Some((200..=299, _)) => Ok(id),
            Some((404, _)) => Err("OpenCode does not know the /adlc-next command. Install the ADLC plugin, then try again".into()),
            Some((status, _)) => Err(format!("the OpenCode server answered {status} to /adlc-next")),
            None => Err("the OpenCode server did not answer /adlc-next".into()),
        }
    }

    /// Give each request of this server a fresh budget, for an action the owner asked for.
    pub fn renew(&mut self) {
        self.deadline = adlc_base::clock::now() + limits().total;
    }

    /// Wait longer and read bigger replies, for a page that the owner is reading: a page of
    /// messages can hold long tool output.
    pub fn patient(&mut self) {
        self.patient = true;
        self.deadline = adlc_base::clock::now() + limits().patient * 2;
    }

    /// One page of the messages of session `id`, newest first, from `cursor` when given.
    pub fn messages_page(&self, id: &str, limit: usize, cursor: Option<&str>) -> Option<Value> {
        if !plain_id(id) {
            return None;
        }
        // The cursor holds the order and direction; the server refuses it together with `order`.
        let mut path = format!("/api/session/{id}/message?limit={limit}");
        match cursor {
            Some(cursor) => path.push_str(&format!("&cursor={}", query_value(cursor))),
            None => path.push_str("&order=desc"),
        }
        self.get_ok(&path)
    }

    /// The status of each session that the server lists, keyed by session id.
    fn statuses(&self) -> Option<Value> {
        self.get_ok("/session/status")
            .filter(|statuses| statuses.is_object())
    }

    fn get_ok(&self, path: &str) -> Option<Value> {
        let (status, body) = self.get(path)?;
        (status == 200).then_some(body)
    }

    fn get(&self, path: &str) -> Option<(u16, Value)> {
        self.send("GET", path, None)
    }

    /// The status code and JSON body of a reply. The password and the body go to curl on
    /// stdin, not argv.
    fn send(&self, method: &str, path: &str, body: Option<&str>) -> Option<(u16, Value)> {
        let (timeout, max_reply) = if self.patient {
            (limits().patient, PATIENT_MAX_REPLY)
        } else {
            (limits().request, MAX_REPLY)
        };
        let limit = self
            .deadline
            .checked_duration_since(adlc_base::clock::now())?
            .min(timeout);
        if limit.is_zero() {
            return None;
        }
        let mut child = Command::new(crate::curl::curl_program())
            .args(["--disable", "--silent", "--globoff", "--noproxy", "*"])
            .args([
                "--proto",
                "=http",
                "--max-time",
                &limit.as_secs_f64().to_string(),
            ])
            .args(["--request", method])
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
        if let Some(body) = body {
            let _ = writeln!(stdin, "header = \"Content-Type: application/json\"");
            let _ = writeln!(stdin, "data-binary = \"{}\"", config_string(body));
        }
        drop(stdin);
        let mut out = Vec::new();
        let read = child
            .stdout
            .take()?
            .take(max_reply + 1)
            .read_to_end(&mut out);
        let _ = child.kill();
        let _ = child.wait();
        read.ok()?;
        let text = String::from_utf8(out).ok()?;
        let (body, status) = text.rsplit_once('\n')?;
        let status: u16 = status.parse().ok()?;
        if text.len() as u64 > max_reply {
            return None;
        }
        Some((status, serde_json::from_str(body).ok()?))
    }
}

#[cfg(test)]
mod budget_tests {
    use super::{Limits, limits};
    use std::time::Duration;

    // The dashboard tests install their own limits, so a busy machine cannot end a request.
    // This pins the limits that every request uses without them.
    #[test]
    fn loading_waits_at_most_half_a_second_per_request_and_1500_ms_in_all() {
        let product = Limits {
            request: Duration::from_millis(500),
            total: Duration::from_millis(1500),
            patient: Duration::from_secs(8),
        };
        assert_eq!(Limits::PRODUCT, product);
        assert_eq!(limits(), product);
        let test = Limits {
            request: Duration::from_millis(1),
            total: Duration::from_millis(2),
            patient: Duration::from_millis(3),
        };
        {
            let _guard = test.install();
            assert_eq!(limits(), test);
        }
        assert_eq!(limits(), product);
    }
}
