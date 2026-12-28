//! The web view of the dashboard. Each test starts `adlc-next dashboard --web` with an isolated
//! home and state folder, reads its one-time link from the output, and talks to it over HTTP.
use crate::support;

use adlc::{git, state};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const RUN_1: &str = "T-00000000000000000000000001";
const RUN_2: &str = "T-00000000000000000000000002";
const CLAUDE_SESSION: &str = "0b9f1c2e-1d2a-4c55-9a77-6f3c2a1b0e9d";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// A saved run that is open at its build step, as ADLC wrote it a minute ago.
fn write_run(common: &Path, run: &str, branch: Option<&str>, session: &str) -> state::RunState {
    let mut st: state::RunState = serde_json::from_value(json!({
        "run": run,
        "request": "Add a synthetic note",
        "branch": branch,
        "session": session,
        "open": 1,
        "status": "open",
        "flail": {},
        "waiting_for": "agent",
        "questions": [],
        "answers": []
    }))
    .unwrap();
    st.branch = branch.map(str::to_owned);
    let dir = state::run_dir(common, run);
    std::fs::create_dir_all(&dir).unwrap();
    state::save_atomic(&dir, &st).unwrap();
    std::fs::write(
        dir.join("step-table.json"),
        r#"{"steps":["plan","build","review"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("log.jsonl"),
        format!(
            "{}\n",
            json!({"ts":now() - 60_000,"request":{"op":"start"},"reply":{"ok":true,"step":"build"}})
        ),
    )
    .unwrap();
    st
}

fn common_dir(path: &Path) -> PathBuf {
    git::discover(path).unwrap().common_dir
}

fn current_branch(path: &Path) -> Option<String> {
    git::discover(path).unwrap().branch
}

/// One reply of the server.
struct Page {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Page {
    fn header(&self, name: &str) -> Option<String> {
        let prefix = format!("{}:", name.to_ascii_lowercase());
        self.head.lines().find_map(|line| {
            line.to_ascii_lowercase()
                .starts_with(&prefix)
                .then(|| line[prefix.len()..].trim().to_owned())
        })
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!("not JSON ({error}): {} {}", self.head, self.text());
        })
    }
}

/// One request on a new connection. The `Host` header names the server unless `headers` has one.
fn send(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> Page {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut head = format!("{method} {path} HTTP/1.1\r\n");
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("host"))
    {
        head.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
    }
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    let body = body.map(Value::to_string).unwrap_or_default();
    if method == "POST" || !body.is_empty() {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap_or_else(|| panic!("no reply head: {}", String::from_utf8_lossy(&raw)));
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse().ok())
        .unwrap_or_else(|| panic!("no status: {head}"));
    Page {
        status,
        head,
        body: raw[split + 4..].to_vec(),
    }
}

/// A running `adlc-next dashboard --web`, stopped when it drops.
struct Dashboard {
    child: Child,
    port: u16,
    /// The one-time code of the printed link, when the output has one.
    code: Option<String>,
    /// The lines of the banner.
    lines: Vec<String>,
}

impl Dashboard {
    fn web(dir: &Path) -> Self {
        Self::start(dir, &["--web", "--no-open", "--port", "0"], |_| {})
    }

    fn with(dir: &Path, tweak: impl FnOnce(&mut Command)) -> Self {
        Self::start(dir, &["--web", "--no-open", "--port", "0"], tweak)
    }

    fn command(dir: &Path, args: &[&str]) -> Command {
        let mut command = support::command();
        command
            .current_dir(dir)
            .arg("dashboard")
            .args(args)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("ADLC_NEXT_STEP_TABLE", "stubs");
        command
    }

    fn start(dir: &Path, args: &[&str], tweak: impl FnOnce(&mut Command)) -> Self {
        let mut command = Self::command(dir, args);
        tweak(&mut command);
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            if stdout.read_line(&mut line).unwrap() == 0 {
                let status = child.wait().unwrap();
                let mut stderr = String::new();
                child
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_string(&mut stderr)
                    .unwrap();
                panic!(
                    "the dashboard ended with {status} before its banner was done: {lines:?} {stderr}"
                );
            }
            let line = line.trim_end().to_owned();
            let done = line.starts_with("Type o and Enter");
            lines.push(line);
            if done {
                break;
            }
        }
        // Keep the read end open, so a later line never meets a closed pipe.
        std::mem::forget(stdout);
        let port = lines
            .iter()
            .find_map(|line| line.strip_prefix("ADLC dashboard: http://127.0.0.1:"))
            .and_then(|rest| rest.trim_end_matches('/').parse().ok())
            .unwrap_or_else(|| panic!("no address in the banner: {lines:?}"));
        let code = lines
            .iter()
            .find_map(|line| line.split_once("#code="))
            .map(|(_, code)| code.trim().to_owned());
        Self {
            child,
            port,
            code,
            lines,
        }
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn get(&self, path: &str) -> Page {
        send(self.port, "GET", path, &[], None)
    }

    /// Swap the one-time code of the link for the session token.
    fn token(&self) -> String {
        self.token_for(self.code.as_deref().expect("the banner holds a link"))
    }

    fn token_for(&self, code: &str) -> String {
        let reply = send(
            self.port,
            "POST",
            "/api/session",
            &[("Origin", &self.origin())],
            Some(&json!({ "code": code })),
        );
        assert_eq!(reply.status, 200, "{}", reply.text());
        reply.json()["token"].as_str().unwrap().to_owned()
    }

    fn api(&self, token: &str, method: &str, path: &str, body: Option<&Value>) -> Page {
        let bearer = format!("Bearer {token}");
        let origin = self.origin();
        send(
            self.port,
            method,
            path,
            &[("Authorization", &bearer), ("Origin", &origin)],
            body,
        )
    }

    fn snapshot(&self, token: &str) -> Value {
        let reply = self.api(token, "GET", "/api/snapshot", None);
        assert_eq!(reply.status, 200, "{}", reply.text());
        reply.json()
    }

    /// The first snapshot that `ready` accepts, for at most 30 seconds.
    fn snapshot_when(&self, token: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let view = self.snapshot(token);
            if view["ok"] == true && ready(&view) {
                return view;
            }
            assert!(
                Instant::now() < deadline,
                "the snapshot never got ready: {view}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn action(&self, token: &str, body: &Value) -> Value {
        let reply = self.api(token, "POST", "/api/action", Some(body));
        assert_eq!(reply.status, 200, "{}", reply.text());
        reply.json()
    }
}

impl Drop for Dashboard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The server-sent events of a signed-in page.
struct Events {
    reader: BufReader<TcpStream>,
}

impl Events {
    fn open(web: &Dashboard, token: &str) -> Self {
        let mut stream = TcpStream::connect(("127.0.0.1", web.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream
            .write_all(
                format!(
                    "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\n\r\n",
                    web.port
                )
                .as_bytes(),
            )
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut head = String::new();
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0, "{head}");
            if line == "\r\n" {
                break;
            }
            head.push_str(&line);
        }
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.contains("text/event-stream"), "{head}");
        Self { reader }
    }

    /// The next snapshot of the stream. A ping line between them is skipped.
    fn snapshot(&mut self) -> Value {
        let mut event = String::new();
        loop {
            let mut line = String::new();
            assert!(
                self.reader.read_line(&mut line).unwrap() > 0,
                "the stream ended"
            );
            let line = line.trim_end();
            if let Some(name) = line.strip_prefix("event: ") {
                event = name.to_owned();
            } else if let Some(data) = line.strip_prefix("data: ") {
                assert_eq!(event, "snapshot");
                return serde_json::from_str(data).unwrap();
            }
        }
    }
}

/// A folder with `git` and `curl`, and the fake programs of `extra`, for a `PATH` that holds
/// only these tools.
#[cfg(unix)]
fn tools(label: &str, extra: &[(&str, &str)]) -> adlc_conformance::fixture::Scratch {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = support::tool_dir(label);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    for name in ["git", "curl"] {
        let path = std::iter::once(PathBuf::from("/usr/bin").join(name))
            .chain(
                std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|dir| dir.join(name)),
            )
            .find(|path| path.is_file())
            .unwrap();
        symlink(path.canonicalize().unwrap(), dir.join(name)).unwrap();
    }
    for (name, body) in extra {
        support::write_executable(&dir.join(name), body, 0o755);
    }
    dir
}

/// The name of the program that opens a link in the browser.
#[cfg(unix)]
const OPENER: &str = if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

#[test]
fn flags_choose_the_view() {
    let path = support::scratch_repo("dashboard-web-flags");
    let common = common_dir(&path);
    write_run(&common, RUN_1, Some("topic"), "child");
    let cli = |args: &[&str]| {
        Dashboard::command(&path, args)
            .env("ADLC_NEXT_REPOS", "")
            .output()
            .unwrap()
    };

    // `--web` starts the server and prints its address and a link with a one-time code.
    let web = Dashboard::web(&path);
    assert_eq!(
        web.lines[0],
        format!("ADLC dashboard: http://127.0.0.1:{}/", web.port)
    );
    assert!(
        web.lines.iter().any(|line| line.starts_with(&format!(
            "Open this link in your browser: http://127.0.0.1:{}/#code=",
            web.port
        ))),
        "{:?}",
        web.lines
    );
    assert!(!web.code.as_deref().unwrap_or_default().is_empty());
    assert_eq!(web.get("/").status, 200);
    drop(web);

    // `--port N` listens on that port.
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let named = Dashboard::start(
        &path,
        &["--web", "--no-open", "--port", &free.to_string()],
        |_| {},
    );
    assert_eq!(named.port, free);
    // A port that another program holds is an error that names the next step.
    let busy = Dashboard::command(&path, &["--web", "--no-open", "--port", &free.to_string()])
        .output()
        .unwrap();
    assert_eq!(busy.status.code(), Some(1), "{busy:?}");
    let stderr = String::from_utf8_lossy(&busy.stderr);
    assert!(
        stderr.contains(&format!("Cannot listen on 127.0.0.1:{free}"))
            && stderr.contains("Choose another port with --port"),
        "{stderr}"
    );
    drop(named);

    // A port that is not a number in range is a usage error. Each of these must fail, so a
    // flag or `--` that follows --port cannot count as its number.
    for args in [
        vec!["--port"],
        vec!["--port", "abc"],
        vec!["--port", "65536"],
        vec!["--port", "-1"],
        vec!["--port", ""],
        vec!["--port", "--"],
        vec!["--port", "--web"],
        vec!["--web", "--port", "--no-open"],
    ] {
        let out = cli(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?} {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Use --port with a port number."),
            "{args:?} {out:?}"
        );
    }

    // `--once` and `--json` still print, also with `--web`, and `--cli` keeps the terminal view,
    // which prints the table when its output is not a terminal.
    for args in [
        vec!["--once"],
        vec!["--web", "--once"],
        vec!["--cli"],
        vec!["--cli", "--once"],
    ] {
        let out = cli(&args);
        assert!(out.status.success(), "{args:?} {out:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("Working and idle (1)"), "{args:?} {text}");
        assert!(!text.contains("ADLC dashboard: http"), "{args:?} {text}");
    }
    for args in [vec!["--json"], vec!["--web", "--json"]] {
        let out = cli(&args);
        assert!(out.status.success(), "{args:?} {out:?}");
        let view: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(view["runs"][0]["run"], RUN_1, "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_link_opens_in_the_browser_or_prints() {
    let path = support::scratch_repo("dashboard-web-opener");
    let seen = path.join("opened.txt");
    let record = format!("#!/bin/sh\nprintf '%s\\n' \"$1\" > '{}'\n", seen.display());
    let working = tools("dashboard-web-opener-ok", &[(OPENER, &record)]);
    let failing = tools(
        "dashboard-web-opener-fails",
        &[(OPENER, "#!/bin/sh\nexit 1\n")],
    );
    let missing = tools("dashboard-web-opener-missing", &[]);

    // Without --no-open the page opens at the one-time link, and the terminal prints no link.
    let web = Dashboard::start(&path, &["--web", "--port", "0"], |command| {
        command.env("PATH", &*working);
    });
    assert!(
        web.lines
            .iter()
            .any(|line| line == "Opened the dashboard in your browser."),
        "{:?}",
        web.lines
    );
    assert!(web.code.is_none(), "{:?}", web.lines);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !seen.exists() {
        assert!(Instant::now() < deadline, "the opener did not run");
        std::thread::sleep(Duration::from_millis(50));
    }
    let opened = std::fs::read_to_string(&seen).unwrap();
    let code = opened
        .trim()
        .strip_prefix(&format!("http://127.0.0.1:{}/#code=", web.port))
        .unwrap_or_else(|| panic!("the opener got {opened}"));
    assert!(!web.token_for(code).is_empty());
    drop(web);

    // An opener that fails, or none, leaves the link in the terminal.
    for (label, tools) in [("fails", &failing), ("missing", &missing)] {
        let web = Dashboard::start(&path, &["--web", "--port", "0"], |command| {
            command.env("PATH", &**tools);
        });
        assert!(
            web.lines
                .iter()
                .any(|line| line.starts_with("Open this link in your browser: http://127.0.0.1:")),
            "{label}: {:?}",
            web.lines
        );
        assert!(!web.token().is_empty(), "{label}");
    }
}

#[test]
fn server_admits_only_its_own_page() {
    let path = support::scratch_repo("dashboard-web-security");
    let web = Dashboard::web(&path);
    let port = web.port;
    let origin = web.origin();
    let code = web.code.clone().unwrap();
    let session = |headers: &[(&str, &str)], code: &str| {
        send(
            port,
            "POST",
            "/api/session",
            headers,
            Some(&json!({ "code": code })),
        )
    };

    // Only the server's own address may name it.
    assert_eq!(web.get("/").status, 200);
    assert_eq!(
        send(
            port,
            "GET",
            "/",
            &[("Host", &format!("localhost:{port}"))],
            None
        )
        .status,
        200
    );
    for host in [
        "evil.test".to_owned(),
        format!("evil.test:{port}"),
        "127.0.0.1".to_owned(),
        format!("127.0.0.1:{}", port.wrapping_add(1)),
        format!("127.0.0.1:{port}.evil.test"),
        format!("evil.test:{port}@127.0.0.1"),
        String::new(),
    ] {
        let reply = send(port, "GET", "/app.js", &[("Host", &host)], None);
        assert_eq!(reply.status, 403, "{host:?}");
        assert!(!reply.text().contains("function"), "{host:?}");
    }
    let no_host = {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .write_all(b"GET / HTTP/1.0\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        raw
    };
    assert!(no_host.starts_with("HTTP/1.1 403"), "{no_host}");

    // A POST needs the server's own origin.
    for origin_header in [
        vec![],
        vec![("Origin", "http://evil.test")],
        vec![("Origin", "null")],
        vec![("Origin", "")],
        vec![("Origin", "https://127.0.0.1:1")],
        vec![(
            "Origin",
            &format!("http://127.0.0.1:{}", port.wrapping_add(1))[..],
        )],
        vec![("Origin", &format!("http://127.0.0.1:{port}.evil.test")[..])],
    ] {
        let reply = session(&origin_header, &code);
        assert_eq!(reply.status, 403, "{origin_header:?} {}", reply.text());
        assert!(!reply.text().contains("token"), "{origin_header:?}");
    }
    // The refused POSTs used no code up: the right origin still gets a token with it. A wrong
    // code gets none.
    let own = [("Origin", origin.as_str())];
    for wrong in ["", "wrong", &"0".repeat(code.len())] {
        let reply = session(&own, wrong);
        assert_eq!(reply.status, 403, "{wrong:?}");
        assert!(reply.json().get("token").is_none());
    }
    let token = {
        let reply = session(&own, &code);
        assert_eq!(reply.status, 200, "{}", reply.text());
        reply.json()["token"].as_str().unwrap().to_owned()
    };
    assert!(!token.is_empty());
    // Each link works once.
    let again = session(&own, &code);
    assert_eq!(again.status, 403);
    assert!(again.json().get("token").is_none());

    // An API call needs the token.
    let bearer = format!("Bearer {token}");
    let wrong = format!("Bearer {}", "0".repeat(token.len()));
    for (method, api) in [
        ("GET", "/api/snapshot"),
        ("GET", "/api/events"),
        ("GET", "/api/chat?run=x"),
        ("GET", "/api/export?run=x"),
        ("POST", "/api/action"),
        ("POST", "/api/prefs"),
    ] {
        for headers in [
            vec![("Origin", origin.as_str())],
            vec![("Origin", origin.as_str()), ("Authorization", "Bearer ")],
            vec![
                ("Origin", origin.as_str()),
                ("Authorization", wrong.as_str()),
            ],
            vec![
                ("Origin", origin.as_str()),
                ("Authorization", token.as_str()),
            ],
            vec![
                ("Origin", origin.as_str()),
                ("Authorization", &format!("Basic {token}")),
            ],
        ] {
            let reply = send(port, method, api, &headers, Some(&json!({})));
            assert_eq!(reply.status, 401, "{method} {api} {headers:?}");
        }
        // A good token does not help a request from another origin or host.
        if method == "POST" {
            let reply = send(
                port,
                method,
                api,
                &[("Origin", "http://evil.test"), ("Authorization", &bearer)],
                Some(&json!({})),
            );
            assert_eq!(reply.status, 403, "{api}");
        }
        let reply = send(
            port,
            method,
            api,
            &[
                ("Host", "evil.test"),
                ("Origin", &origin),
                ("Authorization", &bearer),
            ],
            Some(&json!({})),
        );
        assert_eq!(reply.status, 403, "{api}");
    }
    assert_eq!(web.api(&token, "GET", "/api/snapshot", None).status, 200);
    // The pages answer no cross-site read: the server sets no CORS header.
    for page in [
        send(port, "GET", "/", &[("Origin", "http://evil.test")], None),
        web.api(&token, "GET", "/api/snapshot", None),
    ] {
        assert!(
            page.header("access-control-allow-origin").is_none(),
            "{}",
            page.head
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn server_listens_on_the_loopback_address_only() {
    let path = support::scratch_repo("dashboard-web-loopback");
    let web = Dashboard::web(&path);
    // A server on every address would hold this port on 127.0.0.2 as well.
    let other = TcpListener::bind(("127.0.0.2", web.port));
    assert!(other.is_ok(), "{other:?}");
}

#[test]
fn web_snapshot_sessions_hold_the_root_session() {
    let path = support::scratch_repo("dashboard-web-root-session");
    let common = common_dir(&path);
    let mut held = write_run(&common, RUN_1, Some("topic"), "child");
    held.root_session = Some("ses_root".into());
    state::save_atomic(&state::run_dir(&common, RUN_1), &held).unwrap();
    let mut cli = write_run(&common, RUN_2, Some("topic-two"), "cli");
    cli.root_session = Some("ses_root_cli".into());
    cli.start_session = Some("ses_start_cli".into());
    state::save_atomic(&state::run_dir(&common, RUN_2), &cli).unwrap();

    let web = Dashboard::web(&path);
    let token = web.token();
    let view = web.snapshot_when(&token, |view| {
        view["runs"].as_array().is_some_and(|runs| runs.len() == 2)
    });
    let sessions = |run: &str| -> Vec<String> {
        let row = view["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["run"] == run)
            .unwrap_or_else(|| panic!("no run {run}: {view}"));
        row["sessions"]
            .as_array()
            .expect("sessions")
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let held_row = view["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["run"] == RUN_1)
        .unwrap();
    assert_eq!(held_row["session"]["open"], "child", "{held_row}");
    assert!(sessions(RUN_1).contains(&"ses_root".to_string()), "{view}");
    let cli_row = view["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["run"] == RUN_2)
        .unwrap();
    assert_eq!(cli_row["session"]["open"], "ses_root_cli", "{cli_row}");
    assert!(
        sessions(RUN_2).contains(&"ses_root_cli".to_string()),
        "{view}"
    );
}

#[test]
fn snapshot_and_events_follow_the_runs() {
    let path = support::scratch_repo("dashboard-web-snapshot");
    let common = common_dir(&path);
    write_run(&common, RUN_1, Some("topic"), "child");
    let web = Dashboard::web(&path);
    let token = web.token();
    let view = web.snapshot_when(&token, |view| {
        view["runs"].as_array().is_some_and(|runs| runs.len() == 1)
    });
    let run = &view["runs"][0];
    assert_eq!(run["run"], RUN_1);
    assert_eq!(run["state"], "working", "{run}");
    assert_eq!(run["marker"], "work");
    assert_eq!(run["label"], "Working");
    assert_eq!(run["phase"], "P4");
    assert_eq!(run["phaseName"], "P4 Build");
    assert_eq!(run["step"]["id"], "build");
    assert_eq!(run["title"], Value::Null);
    let percent = run["percent"].as_u64().expect("a percentage");
    assert!(percent < 100, "{run}");
    assert!(
        run["runTime"].as_str().is_some_and(|time| time != "--"),
        "{run}"
    );
    assert!(run["times"]["started"].as_u64().unwrap() > 0);
    // ADLC decides which actions apply.
    assert_eq!(run["canStop"], true);
    assert_eq!(run["canResume"], false);
    assert_eq!(run["canDelete"], true);
    assert_eq!(run["canMessage"], true);
    assert_eq!(run["messageSkip"], Value::Null);
    assert_eq!(run["openchamber"], Value::Null);
    assert_eq!(view["ok"], true);
    assert_eq!(view["all"], false);
    assert_eq!(view["recent"], json!([]));
    assert_eq!(view["repos"][0]["found"], true);
    assert_eq!(
        view["repos"][0]["commonDir"].as_str().unwrap(),
        common.to_str().unwrap()
    );
    assert!(view["groups"].is_array());
    assert!(view["harnesses"].is_array());
    assert_eq!(view["logo"], "mentimeter");

    // A new run arrives on the event stream, which first sends the current snapshot.
    let mut events = Events::open(&web, &token);
    let first = events.snapshot();
    assert_eq!(first["runs"].as_array().unwrap().len(), 1, "{first}");
    write_run(&common, RUN_2, Some("topic-two"), "child-two");
    let deadline = Instant::now() + Duration::from_secs(30);
    let arrived = loop {
        let next = events.snapshot();
        if next["runs"].as_array().unwrap().len() == 2 {
            break next;
        }
        assert!(
            Instant::now() < deadline,
            "no new run on the stream: {next}"
        );
    };
    let mut names: Vec<&str> = arrived["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["run"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, [RUN_1, RUN_2]);

    // A stopped run shows with its resume action, and a finished one is hidden as older.
    let mut stopped = write_run(&common, RUN_2, Some("topic-two"), "child-two");
    stopped.status = state::RunStatus::Stopped;
    state::save_atomic(&state::run_dir(&common, RUN_2), &stopped).unwrap();
    let after = web.snapshot_when(&token, |view| {
        view["runs"]
            .as_array()
            .is_some_and(|runs| runs.iter().any(|run| run["status"] == "stopped"))
    });
    let two = after["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["run"] == RUN_2)
        .unwrap();
    assert_eq!(two["marker"], "stop");
    assert_eq!(two["canStop"], false);

    // The page asks for the older runs, and the snapshot follows.
    let reply = web.api(&token, "POST", "/api/prefs", Some(&json!({"all": true})));
    assert_eq!(reply.status, 200);
    web.snapshot_when(&token, |view| view["all"] == true);
}

#[cfg(unix)]
#[test]
fn actions_act_like_the_terminal_view() {
    let path = support::scratch_repo("dashboard-web-actions");
    let out = support::command()
        .current_dir(&path)
        .args(["start", "Synthetic request"])
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("HOME", &path)
        .env("USERPROFILE", &path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let common = common_dir(&path);
    let run = {
        let runs = std::fs::read_dir(state::runs_dir(&common)).unwrap();
        let names: Vec<String> = runs
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        names[0].clone()
    };
    let st = state::load(&common, &run).unwrap();
    // The run's agent session was started by a session that OpenCode can open.
    state::record_parent(&common, &st.session, "ses_root").unwrap();
    let branch = st.branch.clone().expect("the run has a branch");

    let git_only = tools("dashboard-web-actions-tools", &[]);
    let web = Dashboard::with(&path, |command| {
        command.env("PATH", &*git_only);
    });
    let token = web.token();
    let view = web.snapshot_when(&token, |view| {
        view["runs"].as_array().is_some_and(|runs| runs.len() == 1)
    });
    assert_eq!(view["runs"][0]["run"], run.as_str());
    assert_eq!(view["runs"][0]["canStop"], true, "{}", view["runs"][0]);

    // A message needs an OpenCode server, and the result says that none answers.
    let message = web.action(
        &token,
        &json!({"action": "message", "runs": [run], "text": "How is it going?"}),
    );
    assert!(
        message["message"]
            .as_str()
            .unwrap()
            .contains("no OpenCode server answers"),
        "{message}"
    );
    let empty = web.action(
        &token,
        &json!({"action": "message", "runs": [run], "text": "   "}),
    );
    assert_eq!(empty["ok"], false);
    assert_eq!(empty["message"], "Type a message first.");
    let unknown = web.action(
        &token,
        &json!({"action": "message", "runs": ["T-00000000000000000000000099"], "text": "Hi"}),
    );
    assert_eq!(unknown["ok"], false, "{unknown}");
    let nothing = web.action(&token, &json!({"action": "frobnicate", "runs": [run]}));
    assert_eq!(
        nothing,
        json!({"ok": false, "message": "Unknown action.", "open": null})
    );

    // Open runs a terminal. With no terminal program on the PATH the result names the command
    // that the owner runs by hand.
    #[cfg(unix)]
    {
        let open = web.action(&token, &json!({"action": "open", "runs": [run]}));
        assert_eq!(open["ok"], false, "{open}");
        let text = open["message"].as_str().unwrap();
        assert!(text.contains("Run this in a terminal: cd "), "{text}");
        assert!(text.contains("'opencode' '--session' 'ses_root'"), "{text}");
    }
    let many = web.action(&token, &json!({"action": "open", "runs": []}));
    assert_eq!(many["message"], "Choose one run to open.");

    // Stop an open run. The page shows it stopped.
    let stop = web.action(&token, &json!({"action": "stop", "runs": [run]}));
    assert_eq!(stop["ok"], true, "{stop}");
    assert_eq!(stop["message"], format!("Stopped the run on {branch}."));
    assert_eq!(
        state::load(&common, &run).unwrap().status,
        state::RunStatus::Stopped
    );
    let view = web.snapshot_when(&token, |view| {
        view["runs"]
            .as_array()
            .is_some_and(|runs| runs.iter().any(|row| row["status"] == "stopped"))
    });
    assert_eq!(view["runs"][0]["canStop"], false);
    assert_eq!(view["runs"][0]["canResume"], true, "{}", view["runs"][0]);
    let again = web.action(&token, &json!({"action": "stop", "runs": [run]}));
    assert_eq!(
        again,
        json!({"ok": false, "message": "No open run to stop.", "open": null})
    );

    // Resume the stopped run. The log names the dashboard as the source.
    let resume = web.action(&token, &json!({"action": "resume", "runs": [run]}));
    assert_eq!(resume["ok"], true, "{resume}");
    assert_eq!(resume["message"], "Resumed run #1.");
    assert_eq!(
        state::load(&common, &run).unwrap().status,
        state::RunStatus::Open
    );
    let log = std::fs::read_to_string(state::run_dir(&common, &run).join("log.jsonl")).unwrap();
    let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(
        last["request"],
        json!({"op": "resume", "session": "dashboard", "run": run, "source": "dashboard"}),
        "{last}"
    );
    // An open run, or no run, has nothing to resume.
    web.snapshot_when(&token, |view| view["runs"][0]["status"] == "open");
    for runs in [json!([run]), json!([])] {
        let refused = web.action(&token, &json!({"action": "resume", "runs": runs}));
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["message"], "Choose one stopped run to resume.");
    }

    // Delete the run. The result names no run number, because the page numbers runs again.
    let delete = web.action(&token, &json!({"action": "delete", "runs": [run]}));
    assert_eq!(delete["ok"], true, "{delete}");
    assert_eq!(delete["message"], "Deleted 1 run.");
    assert!(!state::run_dir(&common, &run).exists());
    web.snapshot_when(&token, |view| view["runs"] == json!([]));
    let gone = web.action(&token, &json!({"action": "delete", "runs": [run]}));
    assert_eq!(
        gone,
        json!({"ok": false, "message": "No saved run to delete.", "open": null})
    );
}

#[test]
fn chat_pages_read_the_session() {
    let path = support::scratch_repo("dashboard-web-chat");
    let common = common_dir(&path);
    let branch = current_branch(&path);
    let mut claude = write_run(
        &common,
        RUN_1,
        branch.as_deref(),
        &format!("{CLAUDE_SESSION}:agent"),
    );
    claude.harness_name = Some("claude-code".into());
    state::save_atomic(&state::run_dir(&common, RUN_1), &claude).unwrap();
    // A second run that OpenCode would hold, with no OpenCode server.
    write_run(&common, RUN_2, Some("topic-two"), "child-two");

    let line = |value: Value| format!("{value}\n");
    let mut transcript = String::new();
    for n in 1..=25 {
        let at = format!("2026-01-01T00:{n:02}:00Z");
        transcript.push_str(&line(json!({"type":"user","sessionId":CLAUDE_SESSION,"uuid":format!("u{n}"),"timestamp":at,"message":{"content":format!("Question {n}")}})));
        transcript.push_str(&line(json!({"type":"assistant","sessionId":CLAUDE_SESSION,"uuid":format!("a{n}"),"timestamp":at,"message":{"model":"claude-test","content":[{"type":"text","text":format!("Answer {n}")}]}})));
    }
    // The last answer edits a file and runs the tests, then ends with a text of its own.
    transcript.push_str(&line(json!({"type":"assistant","sessionId":CLAUDE_SESSION,"uuid":"w1","message":{"model":"claude-test","content":[
        {"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"/r/src/a.rs"}},
        {"type":"tool_use","id":"t2","name":"Bash","input":{"command":"cargo nextest run -p x test_a"}}]}})));
    transcript.push_str(&line(
        json!({"type":"user","sessionId":CLAUDE_SESSION,"uuid":"r1","message":{"content":[
        {"type":"tool_result","tool_use_id":"t1","is_error":false},
        {"type":"tool_result","tool_use_id":"t2","is_error":false}]}}),
    ));
    transcript.push_str(&line(json!({"type":"assistant","sessionId":CLAUDE_SESSION,"uuid":"w2","message":{"model":"claude-test","content":[{"type":"text","text":"All done"}]}})));
    let file = path
        .join("home/projects/synthetic")
        .join(format!("{CLAUDE_SESSION}.jsonl"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, transcript).unwrap();
    adlc::launch_env::record(
        &common,
        CLAUDE_SESSION,
        &adlc::launch_env::Launch {
            grant: None,
            eval: None,
            env_file: None,
            routes: Default::default(),
            project: Some(&path),
            transcript: Some(&file),
            remote: false,
        },
    )
    .unwrap();

    let web = Dashboard::web(&path);
    let token = web.token();
    web.snapshot_when(&token, |view| {
        view["runs"].as_array().is_some_and(|runs| runs.len() == 2)
    });
    let page = |query: &str| {
        let reply = web.api(
            &token,
            "GET",
            &format!("/api/chat?run={RUN_1}{query}"),
            None,
        );
        assert_eq!(reply.status, 200, "{}", reply.text());
        reply.json()
    };
    let texts = |page: &Value| -> Vec<String> {
        page["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["text"].as_str().unwrap().to_owned())
            .collect()
    };

    // The newest 20 messages come first, then older pages by cursor, 50 messages in all.
    let newest = page("");
    let shown = texts(&newest);
    assert_eq!(shown.len(), 20, "{newest}");
    assert_eq!(shown[0], "Question 16");
    assert_eq!(shown[19], "Answer 25\n\nAll done");
    assert_eq!(newest["older"], "20");
    let last = &newest["messages"][19];
    assert_eq!(last["speaker"], "agent");
    assert_eq!(last["model"], "claude-test");
    assert_eq!(last["summary"], "Edited a.rs · tests passed");
    assert_eq!(newest["messages"][0]["speaker"], "you");
    let middle = page("&cursor=20");
    let shown = texts(&middle);
    assert_eq!(
        (shown.len(), shown[0].as_str(), shown[19].as_str()),
        (20, "Question 6", "Answer 15")
    );
    assert_eq!(middle["older"], "40");
    let oldest = page("&cursor=40");
    let shown = texts(&oldest);
    assert_eq!(
        (shown.len(), shown[0].as_str(), shown[9].as_str()),
        (10, "Question 1", "Answer 5")
    );
    assert_eq!(oldest["older"], Value::Null);
    // A smaller page, and a limit of 0 that still gives one message.
    let small = page("&limit=5");
    assert_eq!(
        (texts(&small).len(), small["older"].clone()),
        (5, json!("5"))
    );
    assert_eq!(texts(&page("&limit=0")).len(), 1);

    // An OpenCode run with no server says the chat is not available. An unknown run is refused.
    let reply = web.api(&token, "GET", &format!("/api/chat?run={RUN_2}"), None);
    assert_eq!(reply.status, 200);
    let unavailable = reply.json();
    assert_eq!(unavailable["messages"], json!([]));
    assert!(
        unavailable["error"]
            .as_str()
            .unwrap()
            .contains("The chat is not available"),
        "{unavailable}"
    );
    for query in ["", "?run=nope", "?run=T-00000000000000000000000099"] {
        let reply = web.api(&token, "GET", &format!("/api/chat{query}"), None);
        assert_eq!(reply.status, 404, "{query}");
    }
}

#[test]
fn stats_reads_committed_run_records_in_window_for_me() {
    let path = support::scratch_repo("dashboard-web-stats");
    support::git(&path, &["config", "user.email", "me@example.com"]);
    std::fs::create_dir_all(path.join(".adlc/changes/a")).unwrap();
    let record = |run: &str, wall: u64| {
        json!({
            "schema": "adlc.run-record/1",
            "run": run,
            "decisions": [{"id":"D1","kind":"planning","source":"owner","askedAt":1000,"answeredAt":5000,"question":"q","answer":"a"}],
            "level": {"start":"light","final":"full"},
            "stats": {"steps": [
                {"step":"plan","wallMs":wall,"adlcMs":100,"ownerWaitMs":0,"refusals":{"plan-rules":2}},
                {"step":"plan-approval","wallMs":4000,"adlcMs":50,"ownerWaitMs":3950,"refusals":{}}
            ]}
        })
        .to_string()
    };
    std::fs::write(
        path.join(".adlc/changes/a/run-record.json"),
        record("T-1", 1000),
    )
    .unwrap();
    let commit = |email: &str, date: &str, msg: &str| {
        support::git(&path, &["add", ".adlc"]);
        let out = adlc_conformance::test_env::git()
            .args([
                "-c",
                &format!("user.email={email}"),
                "-c",
                "user.name=Someone",
                "commit",
                "-q",
                "-m",
                msg,
            ])
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date)
            .current_dir(&path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let days_ago = |days: u64| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        format!("{} +0000", now.saturating_sub(days * 24 * 60 * 60))
    };
    commit("me@example.com", &days_ago(3), "Mine");
    std::fs::create_dir_all(path.join(".adlc/changes/b")).unwrap();
    std::fs::write(
        path.join(".adlc/changes/b/run-record.json"),
        record("T-2", 2000),
    )
    .unwrap();
    commit("other@example.com", &days_ago(2), "Theirs");
    std::fs::create_dir_all(path.join(".adlc/changes/c")).unwrap();
    std::fs::write(
        path.join(".adlc/changes/c/run-record.json"),
        record("T-3", 3000),
    )
    .unwrap();
    commit("me@example.com", &days_ago(60), "Old");
    let common = common_dir(&path);
    let web = Dashboard::web(&path);
    let token = web.token();
    web.snapshot_when(&token, |view| {
        view["repos"]
            .as_array()
            .is_some_and(|repos| !repos.is_empty())
    });
    let query = |days: u64, scope: &str| {
        let encoded = common.to_str().unwrap().replace('/', "%2F");
        let reply = web.api(
            &token,
            "GET",
            &format!("/api/stats?days={days}&scope={scope}&repo={encoded}"),
            None,
        );
        assert_eq!(reply.status, 200, "{}", reply.text());
        reply.json()
    };
    // (days, scope, runs, decisions answered by you, refusals of plan)
    for (days, scope, runs, owner, refusals) in [
        (30, "me", 1, 1, 2),
        (30, "all", 2, 2, 4),
        (7, "all", 2, 2, 4),
    ] {
        let stats = query(days, scope);
        assert_eq!(stats["next"]["runs"], runs, "{days} {scope}: {stats}");
        assert_eq!(
            stats["next"]["decisions"]["owner"], owner,
            "{days} {scope}: {stats}"
        );
        let plan = stats["next"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step"] == "plan")
            .unwrap();
        assert_eq!(plan["refusals"], refusals, "{days} {scope}: {stats}");
        assert_eq!(plan["rounds"], runs, "{days} {scope}: {stats}");
    }
}

#[test]
fn repository_changes_preview_against_origin() {
    let path = support::scratch_repo("dashboard-web-repo-preview");
    std::fs::create_dir_all(path.join(".adlc")).unwrap();
    std::fs::write(
        path.join(".adlc/config.json"),
        r#"{"gate":{"mode":"warn"},"customKey":1}"#,
    )
    .unwrap();
    support::git(&path, &["add", ".adlc/config.json"]);
    support::git(&path, &["commit", "-q", "-m", "Config"]);
    support::git(&path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    // The checkout differs from origin; the page and the preview read origin.
    std::fs::write(path.join(".adlc/config.json"), r#"{"gate":{"mode":"off"}}"#).unwrap();
    let common = common_dir(&path);
    let web = Dashboard::web(&path);
    let token = web.token();
    web.snapshot_when(&token, |view| {
        view["repos"]
            .as_array()
            .is_some_and(|repos| !repos.is_empty())
    });
    let repo = common.to_str().unwrap().to_owned();
    let page = web.api(
        &token,
        "GET",
        &format!("/api/settings/repository?repo={}", repo.replace('/', "%2F")),
        None,
    );
    let view = page.json();
    assert_eq!(view["base"]["label"], "origin/main", "{view}");
    assert_eq!(view["worktreeDiffers"], true, "{view}");
    let gate = view["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["key"] == "gate.mode")
        .unwrap();
    assert_eq!(gate["value"], "warn", "{view}");
    // (patch, ok, changed keys, removed, a problem)
    for (patch, ok, keys, removed, problem) in [
        (
            json!({"gate": {"mode": "enforce"}}),
            true,
            vec!["gate.mode"],
            false,
            false,
        ),
        (
            json!({"gate": {"mode": null}}),
            true,
            vec!["gate.mode"],
            true,
            false,
        ),
        (
            json!({"gate": {"mode": "strict"}}),
            false,
            vec!["gate.mode"],
            false,
            true,
        ),
        (
            json!({"customKey": null}),
            true,
            vec!["customKey"],
            true,
            false,
        ),
        (
            json!({"planReview": {"diagram": null}}),
            false,
            vec![],
            false,
            false,
        ),
    ] {
        let reply = web.api(
            &token,
            "POST",
            "/api/settings/repository/preview",
            Some(&json!({"repo": repo, "patch": patch})),
        );
        assert_eq!(reply.status, 200, "{}", reply.text());
        let preview = reply.json();
        assert_eq!(preview["ok"], ok, "{patch}: {preview}");
        let changed: Vec<&str> = preview["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["key"].as_str().unwrap())
            .collect();
        assert_eq!(changed, keys, "{patch}: {preview}");
        if let Some(change) = preview["changes"].get(0) {
            assert_eq!(change["removed"], removed, "{patch}: {preview}");
        }
        assert_eq!(
            !preview["problems"].as_array().unwrap().is_empty(),
            problem,
            "{patch}: {preview}"
        );
        assert!(
            preview["request"].as_str().unwrap().ends_with(&format!(
                "```json\n{}\n```",
                serde_json::to_string_pretty(&patch).unwrap()
            )),
            "{preview}"
        );
        let diff = preview["diff"].to_string();
        assert!(!diff.contains("planReview"), "{patch}: {diff}");
    }
}

#[test]
fn logo_follows_the_repository_config() {
    let outside = support::scratch_repo("dashboard-web-logo-outside");
    std::fs::write(outside.join("outside.svg"), "<svg/>").unwrap();
    // (config, the logo shown, whether a warning names the file, the image the server sends)
    type Case = (
        Option<Value>,
        &'static str,
        Option<&'static str>,
        Option<(&'static str, &'static str)>,
    );
    let cases: Vec<Case> = vec![
        (None, "mentimeter", None, None),
        (Some(json!("mentimeter")), "mentimeter", None, None),
        (Some(json!("none")), "none", None, None),
        (
            Some(json!("brand/logo.svg")),
            "custom",
            None,
            Some(("image/svg+xml", "<svg id=\"mine\"/>")),
        ),
        (
            Some(json!("brand/logo.png")),
            "custom",
            None,
            Some(("image/png", "png bytes")),
        ),
        (
            Some(json!("brand/logo.jpeg")),
            "custom",
            None,
            Some(("image/jpeg", "jpeg bytes")),
        ),
        (
            Some(json!("brand/missing.svg")),
            "mentimeter",
            Some("brand/missing.svg"),
            None,
        ),
        (
            Some(json!("brand/huge.svg")),
            "mentimeter",
            Some("brand/huge.svg"),
            None,
        ),
        (
            Some(json!("brand/logo.txt")),
            "mentimeter",
            Some("brand/logo.txt"),
            None,
        ),
        (Some(json!("brand")), "mentimeter", Some("brand"), None),
        (
            Some(json!("../outside.svg")),
            "mentimeter",
            Some("../outside.svg"),
            None,
        ),
        (
            Some(json!("brand/../../outside.svg")),
            "mentimeter",
            Some("brand/../../outside.svg"),
            None,
        ),
        (
            Some(json!(outside.join("outside.svg").to_string_lossy())),
            "mentimeter",
            Some("outside.svg"),
            None,
        ),
        (Some(json!(7)), "mentimeter", None, None),
    ];
    for (n, (config, expected, warned, image)) in cases.into_iter().enumerate() {
        let path = support::scratch_repo(&format!("dashboard-web-logo-{n}"));
        std::fs::create_dir_all(path.join("brand")).unwrap();
        std::fs::write(path.join("brand/logo.svg"), "<svg id=\"mine\"/>").unwrap();
        std::fs::write(path.join("brand/logo.png"), "png bytes").unwrap();
        std::fs::write(path.join("brand/logo.jpeg"), "jpeg bytes").unwrap();
        std::fs::write(path.join("brand/logo.txt"), "text").unwrap();
        std::fs::write(path.join("brand/huge.svg"), vec![b' '; 256 * 1024 + 1]).unwrap();
        std::fs::write(path.join("outside.svg"), "<svg/>").unwrap();
        if let Some(logo) = &config {
            std::fs::create_dir_all(path.join(".adlc")).unwrap();
            std::fs::write(
                path.join(".adlc/config.json"),
                json!({"dashboard": {"logo": logo}}).to_string(),
            )
            .unwrap();
        }
        let web = Dashboard::web(&path);
        let token = web.token();
        let view = web.snapshot_when(&token, |_| true);
        let label = format!("{n} {config:?}");
        assert_eq!(view["logo"], expected, "{label}");
        let warnings: Vec<&Value> = view["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|warning| warning["code"] == "dashboard-logo")
            .collect();
        match warned {
            Some(name) => {
                assert_eq!(warnings.len(), 1, "{label}: {view}");
                let message = warnings[0]["message"].as_str().unwrap();
                assert!(
                    message.contains(name) && message.contains("default logo shows"),
                    "{label}: {message}"
                );
            }
            None => assert!(warnings.is_empty(), "{label}: {warnings:?}"),
        }
        // The image needs no token: the page loads it as a plain image.
        let logo = web.get("/logo");
        match image {
            Some((kind, bytes)) => {
                assert_eq!(logo.status, 200, "{label}");
                assert_eq!(
                    logo.header("content-type").as_deref(),
                    Some(kind),
                    "{label}"
                );
                assert_eq!(logo.text(), bytes, "{label}");
                assert!(
                    logo.header("content-security-policy")
                        .is_some_and(|policy| policy.contains("default-src 'none'")),
                    "{label}: {}",
                    logo.head
                );
            }
            None => assert_eq!(logo.status, 404, "{label}"),
        }
    }
}

#[cfg(unix)]
#[test]
fn a_linked_logo_shows_the_default() {
    let path = support::scratch_repo("dashboard-web-logo-link");
    let outside = support::scratch_repo("dashboard-web-logo-link-target");
    std::fs::write(outside.join("target.svg"), "<svg/>").unwrap();
    std::os::unix::fs::symlink(outside.join("target.svg"), path.join("logo.svg")).unwrap();
    std::fs::create_dir_all(path.join(".adlc")).unwrap();
    std::fs::write(
        path.join(".adlc/config.json"),
        json!({"dashboard": {"logo": "logo.svg"}}).to_string(),
    )
    .unwrap();
    let web = Dashboard::web(&path);
    let token = web.token();
    let view = web.snapshot_when(&token, |_| true);
    assert_eq!(view["logo"], "mentimeter");
    assert!(
        view["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning["code"] == "dashboard-logo")
    );
    assert_eq!(web.get("/logo").status, 404);
}

/// A repository with an origin on `main`, and a second clone that publishes to it.
#[cfg(unix)]
struct Origin {
    root: adlc_conformance::fixture::Scratch,
    main: PathBuf,
    publisher: PathBuf,
}

#[cfg(unix)]
impl Origin {
    fn new(label: &str) -> Self {
        let root = adlc_conformance::target_scratch!(label);
        let top = adlc_conformance::test_paths::plain_canonical(&root);
        let main = top.join("main");
        std::fs::create_dir(&main).unwrap();
        support::init_repo(&main);
        support::git(&main, &["checkout", "-b", "main"]);
        std::fs::write(main.join("a.txt"), "one\n").unwrap();
        support::git(&main, &["add", "a.txt"]);
        support::git(&main, &["commit", "-q", "-m", "First"]);
        support::git(
            &top,
            &[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                "origin.git",
            ],
        );
        support::git(
            &main,
            &[
                "remote",
                "add",
                "origin",
                top.join("origin.git").to_str().unwrap(),
            ],
        );
        support::git(&main, &["push", "-q", "origin", "main"]);
        support::git(&main, &["remote", "set-head", "origin", "main"]);
        support::git(&top, &["clone", "-q", "origin.git", "publisher"]);
        Self {
            root,
            main,
            publisher: top.join("publisher"),
        }
    }

    /// A new commit on origin's `main`. Returns its id.
    fn publish(&self, name: &str) -> String {
        std::fs::write(self.publisher.join(name), "x\n").unwrap();
        support::git(&self.publisher, &["add", name]);
        support::git(&self.publisher, &["commit", "-q", "-m", name]);
        support::git(&self.publisher, &["push", "-q", "origin", "main"]);
        support::git(&self.publisher, &["rev-parse", "HEAD"])
    }

    fn head(&self) -> String {
        support::git(&self.main, &["rev-parse", "HEAD"])
    }
}

#[cfg(unix)]
#[test]
fn new_requests_use_installed_harnesses() {
    let origin = Origin::new("dashboard-web-requests");
    let without = tools("dashboard-web-requests-without", &[]);
    let (opencode_name, opencode_body) = support::opencode_stand_in();
    let with = tools(
        "dashboard-web-requests-with",
        &[
            ("claude", "#!/bin/sh\nexit 0\n"),
            (opencode_name, opencode_body),
        ],
    );
    let common = common_dir(&origin.main);
    let common_text = common.to_str().unwrap().to_owned();
    let request = |web: &Dashboard, token: &str, extra: Value| {
        let mut body = json!({"action": "new", "repo": common_text, "text": "add a button", "harness": "claude"});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        web.action(token, &body)
    };

    // Claude Code is not on the PATH: the page does not offer it, and a request for it is
    // refused before the checkout is touched. A harness that is not known is refused too.
    let first = origin.publish("b.txt");
    let before = origin.head();
    assert_ne!(first, before);
    {
        let web = Dashboard::with(&origin.main, |command| {
            command.env("PATH", &*without);
        });
        let token = web.token();
        let view = web.snapshot_when(&token, |_| true);
        let ids: Vec<&str> = view["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .map(|harness| harness["id"].as_str().unwrap())
            .collect();
        assert!(!ids.contains(&"claude"), "{ids:?}");
        for harness in ["claude", "emacs", ""] {
            let reply = request(&web, &token, json!({"harness": harness}));
            assert_eq!(reply["ok"], false, "{harness:?} {reply}");
            assert!(
                reply["message"]
                    .as_str()
                    .unwrap()
                    .contains("That harness is not installed"),
                "{reply}"
            );
            assert_eq!(reply["open"], Value::Null);
        }
        assert_eq!(
            origin.head(),
            before,
            "a refused request leaves the checkout alone"
        );
    }

    let web = Dashboard::with(&origin.main, |command| {
        command.env("PATH", &*with).env("OPENCHAMBER_RUNTIME", "1");
    });
    let token = web.token();
    let view = web.snapshot_when(&token, |_| true);
    assert_eq!(
        view["harnesses"],
        json!([
            {"id": "openchamber", "label": "OpenChamber"},
            {"id": "opencode", "label": "OpenCode"},
            {"id": "claude", "label": "Claude Code"},
        ])
    );

    // Refusals before any start: no text, no repository, a repository that is not on the page.
    let reply = request(&web, &token, json!({"text": "  "}));
    assert_eq!(reply["message"], "Type the request first.");
    let reply = request(&web, &token, json!({"repo": null}));
    assert_eq!(reply["message"], "Choose a repository first.");
    for repo in [
        origin.root.join("other").to_str().unwrap().to_owned(),
        String::new(),
        "/".into(),
    ] {
        let reply = request(&web, &token, json!({"repo": repo}));
        assert_eq!(reply["ok"], false, "{repo:?} {reply}");
        assert_eq!(reply["message"], "That repository is not on the dashboard.");
    }
    assert_eq!(origin.head(), before);

    // A request in Claude Code opens a terminal link that types the request, after main moved
    // to origin's tip.
    let reply = request(&web, &token, json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    let link = reply["open"].as_str().unwrap();
    let query = link
        .strip_prefix("claude-cli://open?cwd=")
        .unwrap_or_else(|| panic!("{link}"));
    let (cwd, prompt) = query.split_once("&q=").unwrap();
    assert_eq!(
        std::fs::canonicalize(decode(cwd)).unwrap(),
        std::fs::canonicalize(&origin.main).unwrap()
    );
    assert_eq!(decode(prompt), "/adlc-next add a button");
    assert_eq!(
        origin.head(),
        first,
        "a clean main on the default branch moves to origin"
    );

    // Text with marks that a link must escape stays whole.
    let reply = request(&web, &token, json!({"text": "fix a&b #1 \"x\"\nnext line"}));
    let (_, prompt) = reply["open"].as_str().unwrap().split_once("&q=").unwrap();
    assert_eq!(decode(prompt), "/adlc-next fix a&b #1 \"x\"\nnext line");
    // A request that is too long for the link is refused.
    let reply = request(&web, &token, json!({"text": "x".repeat(5000)}));
    assert_eq!(reply["ok"], false);
    assert!(
        reply["message"].as_str().unwrap().contains("too long"),
        "{reply}"
    );

    // A dirty main stays as it is.
    let second = origin.publish("c.txt");
    std::fs::write(origin.main.join("a.txt"), "changed\n").unwrap();
    let reply = request(&web, &token, json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(origin.head(), first);
    assert_eq!(
        std::fs::read_to_string(origin.main.join("a.txt")).unwrap(),
        "changed\n"
    );
    // So does a main with a new file that git does not track yet.
    support::git(&origin.main, &["checkout", "--", "a.txt"]);
    std::fs::write(origin.main.join("scratch.txt"), "note\n").unwrap();
    let reply = request(&web, &token, json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(origin.head(), first);
    std::fs::remove_file(origin.main.join("scratch.txt")).unwrap();

    // A main on another branch stays as it is, and so does the branch main.
    support::git(&origin.main, &["checkout", "-q", "-b", "topic"]);
    let reply = request(&web, &token, json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(origin.head(), first);
    assert_eq!(support::git(&origin.main, &["rev-parse", "main"]), first);
    assert_eq!(
        support::git(&origin.main, &["branch", "--show-current"]),
        "topic"
    );
    support::git(&origin.main, &["checkout", "-q", "main"]);

    // A clean main that origin cannot update, because origin is gone, still starts the request.
    std::fs::rename(
        origin.root.join("origin.git"),
        origin.root.join("moved.git"),
    )
    .unwrap();
    let reply = request(&web, &token, json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(origin.head(), first);
    std::fs::rename(
        origin.root.join("moved.git"),
        origin.root.join("origin.git"),
    )
    .unwrap();
    // With origin back, the next request moves main to the newest tip.
    let reply = request(&web, &token, json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(origin.head(), second);

    // OpenCode and OpenChamber start a session on the OpenCode server. With none running, the
    // result says so and no link opens.
    for harness in ["opencode", "openchamber"] {
        let reply = request(&web, &token, json!({"harness": harness}));
        assert_eq!(reply["ok"], false, "{harness} {reply}");
        assert!(
            reply["message"]
                .as_str()
                .unwrap()
                .contains("no OpenCode server answers"),
            "{harness} {reply}"
        );
        assert_eq!(reply["open"], Value::Null);
    }
}

#[test]
fn page_files_load_from_the_local_server() {
    let path = support::scratch_repo("dashboard-web-page");
    let web = Dashboard::web(&path);

    let index = web.get("/");
    assert_eq!(index.status, 200);
    assert_eq!(
        index.header("content-type").as_deref(),
        Some("text/html; charset=utf-8")
    );
    let policy = index
        .header("content-security-policy")
        .expect("the page has a policy");
    for rule in [
        "default-src 'none'",
        "script-src 'self'",
        "connect-src 'self'",
        "frame-ancestors 'none'",
        "font-src https://static.mentimeter.com",
    ] {
        assert!(policy.contains(rule), "{rule}: {policy}");
    }
    assert_eq!(
        index.header("x-content-type-options").as_deref(),
        Some("nosniff")
    );
    assert_eq!(index.header("cache-control").as_deref(), Some("no-store"));

    // Everything that the page loads by a tag comes from this server, so a font server that
    // does not answer cannot stop the page. The page needs no token to load.
    let html = index.text();
    let mut local = Vec::new();
    for attribute in ["src=\"", "href=\""] {
        for part in html.split(attribute).skip(1) {
            let target = part.split('"').next().unwrap();
            if !target.starts_with("data:") {
                local.push(target.to_owned());
            }
        }
    }
    assert!(
        local.contains(&"/app.js".to_owned()) && local.contains(&"/app.css".to_owned()),
        "{local:?}"
    );
    for target in &local {
        assert!(
            target.starts_with('/') && !target.starts_with("//"),
            "{target}"
        );
        assert_eq!(web.get(target).status, 200, "{target}");
    }
    let script = web.get("/app.js");
    assert_eq!(
        script.header("content-type").as_deref(),
        Some("text/javascript; charset=utf-8")
    );
    assert!(!script.body.is_empty());
    let style = web.get("/app.css");
    assert_eq!(
        style.header("content-type").as_deref(),
        Some("text/css; charset=utf-8")
    );
    assert!(!style.body.is_empty());

    // A path that is not a page file needs the token, and a POST to a page file is no page.
    assert_eq!(web.get("/api/nothing").status, 401);
    assert_eq!(web.get("/app.js/../api/snapshot").status, 401);
    assert_ne!(
        send(
            web.port,
            "POST",
            "/app.js",
            &[("Origin", &web.origin())],
            Some(&json!({}))
        )
        .status,
        200
    );
    let token = web.token();
    assert_eq!(web.api(&token, "GET", "/api/nothing", None).status, 404);
}

#[test]
fn page_files_can_come_from_a_folder() {
    let path = support::scratch_repo("dashboard-web-assets");
    let folder = path.join("assets");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("index.html"), "<p>own page</p>").unwrap();
    let web = Dashboard::with(&path, |command| {
        command.env("ADLC_DASHBOARD_ASSETS", &folder);
    });
    assert!(
        web.lines
            .iter()
            .any(|line| line == "Serving the page files from ADLC_DASHBOARD_ASSETS."),
        "{:?}",
        web.lines
    );
    assert_eq!(web.get("/").text(), "<p>own page</p>");
    // A file that the folder lacks comes from the binary.
    assert!(!web.get("/app.js").body.is_empty());
}

/// The dashboard serves another program (an OpenChamber extension's service): `--serve` prints one
/// JSON line with a fresh in-memory token and exits when its input closes; the snapshot says
/// whether OpenCode answered; the idle flag is accepted; browser flags are refused with it; and
/// the settings view can be asked for a registered repository.
#[test]
fn the_web_dashboard_serves_another_program() {
    let path = support::scratch_repo("dashboard-web-serve");
    let common = common_dir(&path);
    write_run(&common, RUN_1, Some("topic"), "child");

    // Flags of the browser dashboard cannot be combined with --serve.
    for args in [
        &["--serve", "--once"][..],
        &["--serve", "--json"][..],
        &["--serve", "--cli"][..],
        &["--serve", "--no-open"][..],
    ] {
        let out = Dashboard::command(&path, args).output().unwrap();
        assert!(!out.status.success(), "{args:?} must be a usage error");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("--serve"), "{args:?}: {stderr}");
    }

    let mut command = Dashboard::command(&path, &["--serve", "--port", "0"]);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let info: Value = serde_json::from_str(line.trim())
        .unwrap_or_else(|_| panic!("serve mode prints one JSON line, got {line:?}"));
    let url = info["url"].as_str().expect("a url");
    let port: u16 = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|port| port.parse().ok())
        .unwrap_or_else(|| panic!("a loopback url, got {url}"));
    let token = info["token"].as_str().expect("a token").to_owned();
    assert_eq!(token.len(), 64, "a fresh 64 hex token");
    assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(!line.contains("#code="));

    // The token signs API calls; no browser token was written.
    let bearer = format!("Bearer {token}");
    let deadline = Instant::now() + Duration::from_secs(30);
    let view = loop {
        let reply = send(
            port,
            "GET",
            "/api/snapshot",
            &[("Authorization", &bearer)],
            None,
        );
        assert_eq!(reply.status, 200, "{}", reply.text());
        let view = reply.json();
        if view["ok"] == true && view["runs"].as_array().is_some_and(|runs| runs.len() == 1) {
            break view;
        }
        assert!(
            Instant::now() < deadline,
            "the snapshot never got ready: {view}"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    // This computer has no OpenCode service for the dashboard to read, and the snapshot says so.
    assert_eq!(view["opencodeConnected"], false, "{view}");
    assert!(
        view["runs"][0]["session"].is_object(),
        "the run keeps its session fields"
    );
    assert!(
        !path.join(".local/state/adlc/dashboard-token").exists(),
        "serve mode never writes the browser's saved token"
    );

    // The idle flag is accepted and changes nothing else.
    let origin = format!("http://127.0.0.1:{port}");
    let idle = send(
        port,
        "POST",
        "/api/idle",
        &[("Authorization", &bearer), ("Origin", &origin)],
        Some(&json!({ "idle": true })),
    );
    assert_eq!(idle.status, 200, "{}", idle.text());
    assert_eq!(idle.json(), json!({ "ok": true, "idle": true }));

    // Settings can be asked for the registered repository, and only for one.
    let wanted = common.to_str().unwrap();
    let reply = send(
        port,
        "GET",
        &format!("/api/settings?repo={wanted}"),
        &[("Authorization", &bearer)],
        None,
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["ok"], true, "{body}");
    assert!(body["settings"].is_array(), "{body}");
    let refused = send(
        port,
        "GET",
        "/api/settings?repo=/etc",
        &[("Authorization", &bearer)],
        None,
    );
    assert_eq!(refused.status, 404, "{}", refused.text());
    let working = send(
        port,
        "GET",
        "/api/settings?repo=",
        &[("Authorization", &bearer)],
        None,
    );
    assert_eq!(working.status, 200, "an empty repo is the working folder");

    // Closing the input ends the process, like the service exiting.
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "serve mode kept running after its input closed"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
}

/// `/api/why` explains the run's open step, recorded signals and course changes, and
/// `/api/feedback` passes the feedback reply or its refusal (a run without a pull request).
#[test]
fn why_and_feedback_reach_the_dashboard_server() {
    let path = support::scratch_repo("dashboard-web-why");
    let common = common_dir(&path);
    let mut st = write_run(&common, RUN_1, Some("topic"), "child");
    let dir = state::run_dir(&common, RUN_1);
    st.branch_pushed = Some("b".repeat(40));
    state::save_atomic(&dir, &st).unwrap();
    std::fs::write(
        dir.join("signals.json"),
        json!({
            "base": "a".repeat(40),
            "signals": [{"id": "behavior-change", "from": "diff", "reason": "Changes behavior."}],
            "steps": ["plan", "build", "review"],
            "notRun": [],
            "reviewers": [],
            "size": "small"
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("log.jsonl"),
        [
            json!({"ts": now() - 5000, "event": "plan-approved"}),
            json!({"ts": now() - 4000, "event": "signal-after-approval", "signal": "behavior-change", "reason": "The build changed behavior."}),
            json!({"ts": now() - 3000, "event": "feedback-round", "round": 1, "items": ["R1"], "steps": ["build"]}),
        ]
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>(),
    )
    .unwrap();

    let web = Dashboard::web(&path);
    let token = web.token();
    let view = web.snapshot_when(&token, |view| {
        view["runs"].as_array().is_some_and(|runs| runs.len() == 1)
    });
    assert_eq!(view["runs"][0]["base"], json!("a".repeat(40)), "{view}");
    assert_eq!(view["runs"][0]["headSha"], json!("b".repeat(40)), "{view}");

    let why = web.api(&token, "GET", &format!("/api/why?run={RUN_1}"), None);
    assert_eq!(why.status, 200, "{}", why.text());
    let body = why.json();
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["run"], RUN_1);
    assert!(body["step"]["why"].is_string(), "{body}");
    assert_eq!(body["signals"][0]["id"], "behavior-change", "{body}");
    assert_eq!(body["signals"][0]["reason"], "Changes behavior.", "{body}");
    assert_eq!(
        body["addedAfterApproval"][0]["signal"], "behavior-change",
        "{body}"
    );
    assert_eq!(body["rounds"][0]["round"], 1, "{body}");
    assert_eq!(body["rounds"][0]["items"], json!(["R1"]), "{body}");

    // No pull request record: the feedback endpoint returns the refusal JSON.
    let feedback = web.api(&token, "GET", &format!("/api/feedback?run={RUN_1}"), None);
    assert_eq!(feedback.status, 200, "{}", feedback.text());
    let body = feedback.json();
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["refusal"]["code"], "no-pull-request", "{body}");

    // A run the snapshot does not hold answers 404 on both.
    for endpoint in ["why", "feedback"] {
        let missing = web.api(
            &token,
            "GET",
            &format!("/api/{endpoint}?run=T-ffffffffffffffffffffffffffff"),
            None,
        );
        assert_eq!(missing.status, 404, "{endpoint}: {}", missing.text());
    }
}

/// The dashboard server can start outside every clone (the OpenChamber service starts it in
/// the home folder). Feedback still reads the run's repository instead of refusing with a
/// working-directory error.
#[test]
fn feedback_reads_a_registered_repository_when_the_server_starts_outside_a_clone() {
    let path = support::scratch_repo("dashboard-web-feedback-outside");
    let common = common_dir(&path);
    write_run(&common, RUN_1, Some("topic"), "child");
    let list = path.join("repos.json");
    adlc::dashboard::repos::add_named(&list, &common).unwrap();
    let outside = support::tool_dir("dashboard-web-feedback-outside-cwd");
    let web = Dashboard::with(&path, |command| {
        command
            .current_dir(&outside.path)
            .env("ADLC_NEXT_REPOS", &list);
    });
    let token = web.token();
    let view = web.snapshot_when(&token, |view| {
        view["runs"].as_array().is_some_and(|runs| runs.len() == 1)
    });
    assert_eq!(view["runs"][0]["run"], RUN_1, "{view}");

    let feedback = web.api(&token, "GET", &format!("/api/feedback?run={RUN_1}"), None);
    assert_eq!(feedback.status, 200, "{}", feedback.text());
    let body = feedback.json();
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["refusal"]["code"], "no-pull-request", "{body}");
}

/// The dashboard server can start outside every clone (the OpenChamber service starts it in
/// the home folder). The Repository tab and its preview still read origin's default branch
/// from the registered repository's checkout.
#[test]
fn repository_settings_read_origin_when_the_server_starts_outside_a_clone() {
    let path = support::scratch_repo("dashboard-web-repo-outside");
    std::fs::create_dir_all(path.join(".adlc")).unwrap();
    std::fs::write(
        path.join(".adlc/config.json"),
        r#"{"gate":{"mode":"warn"}}"#,
    )
    .unwrap();
    support::git(&path, &["add", ".adlc/config.json"]);
    support::git(&path, &["commit", "-q", "-m", "Config"]);
    support::git(&path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let common = common_dir(&path);
    let list = path.join("repos.json");
    adlc::dashboard::repos::add_named(&list, &common).unwrap();
    let outside = support::tool_dir("dashboard-web-repo-outside-cwd");

    let mut command = Dashboard::command(&path, &["--serve", "--port", "0"]);
    command
        .current_dir(&outside.path)
        .env("ADLC_NEXT_REPOS", &list)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let info: Value = serde_json::from_str(line.trim())
        .unwrap_or_else(|_| panic!("serve mode prints one JSON line, got {line:?}"));
    let url = info["url"].as_str().expect("a url");
    let port: u16 = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|port| port.parse().ok())
        .unwrap_or_else(|| panic!("a loopback url, got {url}"));
    let token = info["token"].as_str().expect("a token").to_owned();
    let bearer = format!("Bearer {token}");
    let wanted = common.to_string_lossy().into_owned();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let reply = send(
            port,
            "GET",
            "/api/snapshot",
            &[("Authorization", &bearer)],
            None,
        );
        assert_eq!(reply.status, 200, "{}", reply.text());
        let view = reply.json();
        if view["ok"] == true
            && view["repos"].as_array().is_some_and(|repos| {
                repos
                    .iter()
                    .any(|repo| repo["commonDir"].as_str() == Some(wanted.as_str()))
            })
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the snapshot never listed the repository: {view}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    let page = send(
        port,
        "GET",
        &format!(
            "/api/settings/repository?repo={}",
            wanted.replace('/', "%2F")
        ),
        &[("Authorization", &bearer)],
        None,
    );
    assert_eq!(page.status, 200, "{}", page.text());
    let view = page.json();
    assert_eq!(view["base"]["label"], "origin/main", "{view}");
    assert_eq!(view["problem"], Value::Null, "{view}");
    let gate = view["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|setting| setting["key"] == "gate.mode")
        .unwrap();
    assert_eq!(gate["value"], "warn", "{view}");

    let origin = format!("http://127.0.0.1:{port}");
    let reply = send(
        port,
        "POST",
        "/api/settings/repository/preview",
        &[("Authorization", &bearer), ("Origin", &origin)],
        Some(&json!({
            "repo": wanted,
            "patch": {"rounds": {"perCause": 3}},
        })),
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    let preview = reply.json();
    assert_eq!(preview["ok"], true, "{preview}");
    assert_eq!(preview["base"]["label"], "origin/main", "{preview}");
    assert_eq!(
        preview["base"]["ref"], "refs/remotes/origin/main",
        "{preview}"
    );

    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "serve mode kept running after its input closed"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
}

/// Each run row names its chats and its recorded pull request, and `/api/replay` gives the
/// run's timeline: the start, the step visits in order, the plan approval, the pull request.
#[test]
fn run_rows_carry_their_chats_pull_request_and_replay() {
    let path = support::scratch_repo("dashboard-web-replay");
    let common = common_dir(&path);
    let mut st = write_run(&common, RUN_1, Some("topic"), "child");
    let dir = state::run_dir(&common, RUN_1);
    st.pull_request = Some(state::PullRequestRef {
        url: "https://github.com/acme/billing-api/pull/57".into(),
        number: 57,
    });
    state::save_atomic(&dir, &st).unwrap();
    let t0 = now() - 10_000;
    let lines = [
        json!({"ts": t0, "request": {"op": "start"}, "reply": {"ok": true, "step": "plan"}, "ms": 5}),
        json!({"ts": t0 + 1000, "request": {"op": "next"}, "reply": {"ok": true, "step": "plan", "waitingFor": "owner"}, "ms": 5}),
        json!({"ts": t0 + 1500, "event": "plan-approved"}),
        json!({"ts": t0 + 2000, "request": {"op": "answer"}, "reply": {"ok": true, "step": "plan", "waitingFor": "agent"}, "ms": 5}),
        json!({"ts": t0 + 3000, "request": {"op": "next"}, "reply": {"ok": true, "step": "test-first", "waitingFor": "agent"}, "ms": 5}),
        json!({"ts": t0 + 4000, "request": {"op": "next"}, "reply": {"ok": true, "step": "pull-request", "waitingFor": "agent"}, "ms": 5}),
        json!({"ts": t0 + 4500, "event": "pull-request", "number": 57, "url": "https://github.com/acme/billing-api/pull/57"}),
    ];
    std::fs::write(
        dir.join("log.jsonl"),
        lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>(),
    )
    .unwrap();

    // A second run has an early draft before its review step, and no pull request in state.
    let mut early = write_run(&common, RUN_2, Some("early"), "child-early");
    let early_dir = state::run_dir(&common, RUN_2);
    early.pull_request = None;
    state::save_atomic(&early_dir, &early).unwrap();
    let t1 = now() - 9_000;
    std::fs::write(
        early_dir.join("early-draft.json"),
        json!({
            "schema": "adlc.early-draft/1",
            "commit": "abc",
            "pull": {
                "number": 58,
                "url": "https://github.com/acme/billing-api/pull/58",
                "author": "owner",
            },
        })
        .to_string(),
    )
    .unwrap();
    let early_lines = [
        json!({"ts": t1, "request": {"op": "start"}, "reply": {"ok": true, "step": "build"}, "ms": 5}),
        json!({"ts": t1 + 990, "event": "early-draft", "number": 58, "result": "opened", "reused": false}),
        json!({"ts": t1 + 1000, "request": {"op": "done"}, "reply": {"ok": true, "step": "review", "waitingFor": "agent"}, "ms": 5}),
    ];
    std::fs::write(
        early_dir.join("log.jsonl"),
        early_lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>(),
    )
    .unwrap();

    let web = Dashboard::web(&path);
    let token = web.token();
    let view = web.snapshot_when(&token, |view| {
        view["runs"].as_array().is_some_and(|runs| runs.len() == 2)
    });
    let run = view["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["run"] == RUN_1)
        .unwrap();
    // The run's chats: the open session and the watched ones, without repeats.
    let sessions: Vec<&str> = run["sessions"]
        .as_array()
        .expect("sessions")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(sessions.contains(&"child"), "{sessions:?}");
    assert_eq!(run["sessions"].as_array().unwrap().len(), sessions.len());
    // The recorded pull request comes from run state, which the run record also keeps.
    assert_eq!(
        run["pullRequest"],
        json!({"url": "https://github.com/acme/billing-api/pull/57", "number": 57})
    );

    let replay = web.api(&token, "GET", &format!("/api/replay?run={RUN_1}"), None);
    assert_eq!(replay.status, 200, "{}", replay.text());
    let body = replay.json();
    assert_eq!(body["ok"], true);
    assert_eq!(body["run"], RUN_1);
    let entries = body["entries"].as_array().expect("entries");
    let kinds: Vec<&str> = entries.iter().filter_map(|e| e["kind"].as_str()).collect();
    assert!(kinds.first() == Some(&"start"), "{kinds:?}");
    assert!(kinds.contains(&"step"), "{kinds:?}");
    assert!(kinds.contains(&"approval"), "{kinds:?}");
    assert!(kinds.contains(&"pr"), "{kinds:?}");
    let steps: Vec<&str> = entries
        .iter()
        .filter(|e| e["kind"] == "step")
        .filter_map(|e| e["step"].as_str())
        .collect();
    assert!(
        steps.contains(&"plan") && steps.contains(&"test-first") && steps.contains(&"pull-request"),
        "{steps:?}"
    );
    let pr = entries.iter().find(|e| e["kind"] == "pr").unwrap();
    assert_eq!(pr["url"], "https://github.com/acme/billing-api/pull/57");
    assert_eq!(pr["text"], "Pull request #57 opened");
    // Times are oldest first.
    let times: Vec<u64> = entries.iter().filter_map(|e| e["at"].as_u64()).collect();
    let mut sorted = times.clone();
    sorted.sort();
    assert_eq!(times, sorted);

    // The early draft is the row's pull request before the pull-request step records one, and
    // the replay places its opening before the review step that follows it.
    let early_row = view["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["run"] == RUN_2)
        .unwrap();
    assert_eq!(
        early_row["pullRequest"],
        json!({"url": "https://github.com/acme/billing-api/pull/58", "number": 58})
    );
    let early_replay = web.api(&token, "GET", &format!("/api/replay?run={RUN_2}"), None);
    assert_eq!(early_replay.status, 200, "{}", early_replay.text());
    let early_body = early_replay.json();
    let early_entries = early_body["entries"].as_array().expect("entries");
    let early_pr = early_entries
        .iter()
        .find(|e| e["kind"] == "pr")
        .expect("draft pull request event");
    assert_eq!(early_pr["at"], json!(t1 + 990));
    assert_eq!(
        early_pr["url"],
        "https://github.com/acme/billing-api/pull/58"
    );
    assert_eq!(early_pr["text"], "Draft pull request #58 opened");
    let early_pr_at = early_entries
        .iter()
        .position(|e| e["kind"] == "pr")
        .unwrap();
    let review_at = early_entries
        .iter()
        .position(|e| e["kind"] == "step" && e["step"] == "review")
        .unwrap();
    assert!(early_pr_at < review_at, "{early_entries:?}");

    // A run the snapshot does not hold answers 404.
    let missing = web.api(
        &token,
        "GET",
        "/api/replay?run=T-ffffffffffffffffffffffffffff",
        None,
    );
    assert_eq!(missing.status, 404, "{}", missing.text());
}
