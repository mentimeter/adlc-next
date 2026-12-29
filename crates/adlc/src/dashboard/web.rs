//! The web view of the dashboard: a small HTTP server on the loopback address and one page.
//!
//! - The server listens on `127.0.0.1` only. It accepts a request only when its `Host` header
//!   names that address, and a `POST` only when its `Origin` header does too.
//! - The session token lives in a file that only its owner may read, in the state folder, so a
//!   browser stays signed in when the dashboard starts again. The browser gets a one-time code
//!   in the address it opens, and the page swaps that code for the token. Every API call then
//!   sends the token in an `Authorization` header. The token keeps other accounts on this
//!   computer out; the `Host` and `Origin` checks keep web pages out.
//! - The page only draws what the snapshot says. ADLC decides which actions apply.
use super::{Row, State, actions, export, opencode, web_chat};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime},
};

const INDEX: &str = include_str!("web/index.html");
const APP_JS: &str = include_str!("web/app.js");
const APP_CSS: &str = include_str!("web/app.css");
const THEME_JS: &str = include_str!("web/theme.js");

/// How often the server collects the runs again.
const REFRESH: Duration = Duration::from_secs(2);
/// How often the server collects the runs again while the extension's service says no ADLC view is open.
const IDLE_REFRESH: Duration = Duration::from_secs(15);
/// The biggest request head and body that the server reads.
const MAX_HEAD: usize = 32 * 1024;
const MAX_BODY: usize = 256 * 1024;
/// The biggest logo file that the server sends.
const MAX_LOGO: u64 = 256 * 1024;

pub struct Options {
    pub cwd: PathBuf,
    pub list: Option<PathBuf>,
    pub all: bool,
    /// The port to listen on. Zero picks a free port.
    pub port: u16,
    /// Open the browser at start.
    pub open_browser: bool,
    /// Headless mode for another program: a fresh token in memory, one JSON line with the
    /// address and the token, no browser, no stdin commands, and exit when stdin closes.
    pub serve: bool,
    pub eval: Option<crate::eval::EvalMode>,
}

struct Live {
    all: bool,
    version: u64,
    snapshot: Value,
    rows: Vec<Row>,
    known: BTreeMap<String, opencode::Info>,
    refresh: bool,
    /// Counts changes of the settings files; the page reloads its settings when it moves.
    settings_version: u64,
}

struct Shared {
    token: String,
    codes: Mutex<Vec<String>>,
    port: u16,
    options: Options,
    /// Whether the server started outside every git clone, from its start folder.
    outside_clone: bool,
    live: Mutex<Live>,
    changed: Condvar,
    /// A folder to read the page files from on each request, for work on the page itself.
    assets: Option<PathBuf>,
    /// The harnesses installed when the dashboard started: see [`installed_harnesses`].
    harnesses: Value,
    /// The Stats page numbers, kept for a minute for each query.
    stats_cache: Mutex<std::collections::HashMap<String, (std::time::Instant, Value)>>,
    /// Set by the extension's service while no ADLC view is open: collect less often.
    idle: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

/// Run `f` with `top` as the trusted-program working folder when the server started outside
/// every clone. When it started inside a clone, keep its start folder as the lookup.
pub(crate) fn with_repository_lookup<T>(
    outside_clone: bool,
    top: &Path,
    f: impl FnOnce() -> T,
) -> T {
    if outside_clone {
        adlc_base::program::with_working_directory(top, f)
    } else {
        f()
    }
}

fn now() -> u64 {
    adlc_base::clock::now_ms()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn secret() -> io::Result<String> {
    Ok(hex(&crate::forward::random()?))
}

/// The session token: the one in the state folder's `dashboard-token`, or a new one saved
/// there. A file that others may read, or that holds no token, is replaced. When the folder
/// cannot hold the file, the token lives in memory only, and a restart signs the browser out.
fn session_token() -> io::Result<String> {
    match super::repos::state_folder() {
        Some(folder) => token_in(&folder),
        None => secret(),
    }
}

fn token_in(folder: &Path) -> io::Result<String> {
    let file = folder.join("dashboard-token");
    if let Some(token) = read_private_token(&file) {
        return Ok(token);
    }
    let token = secret()?;
    if write_private_token(folder, &file, &token).is_err() {
        eprintln!(
            "Cannot save the dashboard sign-in at {}, so a restart needs a new link. Check that folder's permissions.",
            file.display()
        );
    }
    Ok(token)
}

fn read_private_token(file: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(file).ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    let text = std::fs::read_to_string(file).ok()?;
    let token = text.trim();
    (token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| token.to_owned())
}

fn write_private_token(folder: &Path, file: &Path, token: &str) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let partial = folder.join(format!("dashboard-token.{}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options
        .open(&partial)
        .and_then(|mut out| out.write_all(format!("{token}\n").as_bytes()))
        .and_then(|()| std::fs::rename(&partial, file));
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// Compare two secrets in time that does not depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// Start the server, open the browser and serve until the process ends.
pub fn run(options: Options) -> io::Result<()> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, options.port)))
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "Cannot listen on 127.0.0.1:{}: {error}. Choose another port with --port, or leave it out to pick a free one.",
                    options.port
                ),
            )
        })?;
    let port = listener.local_addr()?.port();
    let open_browser = options.open_browser;
    // Serve mode never reuses the saved browser sign-in: its token lives in memory only.
    let token = if options.serve {
        secret()?
    } else {
        session_token()?
    };
    // Only positive evidence counts: a failed discovery inside a clone keeps its start folder.
    let outside_clone = crate::git::outside_any_checkout(&options.cwd);
    let shared = Arc::new(Shared {
        token,
        codes: Mutex::new(Vec::new()),
        port,
        outside_clone,
        live: Mutex::new(Live {
            all: options.all,
            version: 0,
            snapshot: json!({"ok": false}),
            rows: Vec::new(),
            known: BTreeMap::new(),
            refresh: true,
            settings_version: 0,
        }),
        options,
        changed: Condvar::new(),
        assets: std::env::var_os("ADLC_DASHBOARD_ASSETS")
            .map(PathBuf::from)
            .filter(|path| path.is_dir()),
        harnesses: installed_harnesses(),
        stats_cache: Mutex::new(std::collections::HashMap::new()),
        idle: AtomicBool::new(false),
    });
    {
        let shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("dashboard-web-collect".into())
            .spawn(move || collector(&shared))?;
    }
    {
        let shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("dashboard-web-settings".into())
            .spawn(move || settings_watch(&shared))?;
    }
    {
        let shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("dashboard-web-accept".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let shared = Arc::clone(&shared);
                    let _ = thread::Builder::new()
                        .name("dashboard-web-request".into())
                        .spawn(move || {
                            let _ = handle(stream, &shared);
                        });
                }
            })?;
    }
    if shared.options.serve {
        // One line for the program that started us, then serve until its input closes.
        println!(
            "{}",
            json!({"url": format!("http://127.0.0.1:{port}"), "token": shared.token})
        );
        let _ = io::stdout().flush();
        let stdin = io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.lock().read_line(&mut line) {
                // Input closed: the parent is gone, so stop collecting for nobody.
                Ok(0) | Err(_) => return Ok(()),
                Ok(_) => {}
            }
        }
    }
    println!("ADLC dashboard: http://127.0.0.1:{port}/");
    if shared.assets.is_some() {
        println!("Serving the page files from ADLC_DASHBOARD_ASSETS.");
    }
    let link = new_link(&shared)?;
    if open_browser && open_url(&link) {
        println!("Opened the dashboard in your browser.");
    } else {
        println!("Open this link in your browser: {link}");
    }
    println!("Type o and Enter for a new link, q and Enter to stop. Ctrl-C stops too.");
    let stdin = io::stdin();
    let mut line = String::new();
    loop {
        line.clear();
        match stdin.lock().read_line(&mut line) {
            Ok(0) | Err(_) => loop {
                // No input to read: serve until the process ends.
                thread::park();
            },
            Ok(_) => match line.trim() {
                "q" | "quit" => return Ok(()),
                "o" | "open" => {
                    let link = new_link(&shared)?;
                    if !(open_browser && open_url(&link)) {
                        println!("Open this link in your browser: {link}");
                    }
                }
                _ => println!("Type o and Enter for a new link, q and Enter to stop."),
            },
        }
    }
}

/// A link with a new one-time code.
fn new_link(shared: &Shared) -> io::Result<String> {
    let code = secret()?;
    let mut codes = lock(&shared.codes);
    // Only the newest few codes stay valid.
    codes.push(code.clone());
    let extra = codes.len().saturating_sub(4);
    codes.drain(..extra);
    Ok(format!("http://127.0.0.1:{}/#code={code}", shared.port))
}

fn open_url(url: &str) -> bool {
    let mut command = if cfg!(target_os = "macos") {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    } else if cfg!(windows) {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]).arg(url);
        command
    } else {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn collector(shared: &Shared) {
    loop {
        let all = lock(&shared.live).all;
        let at = now();
        let collected =
            super::collect(&shared.options.cwd, shared.options.list.as_deref(), all, at);
        let mut known = lock(&shared.live).known.clone();
        let snapshot = match collected {
            Ok(mut view) => {
                // With nothing to show, the page shows the newest older runs instead.
                let mut recent = if !all && view.runs.is_empty() {
                    recent_runs(shared, at)
                } else {
                    Vec::new()
                };
                let both: Vec<Row> = view.runs.iter().chain(&recent).cloned().collect();
                let ids = opencode::session_ids(&both);
                let watched = opencode::watched_ids(&both, &ids);
                let opencode_online = match opencode::load(&ids, &watched) {
                    Some(infos) => {
                        known.extend(infos);
                        true
                    }
                    None => {
                        known.clear();
                        false
                    }
                };
                opencode::apply(&mut view.runs, &known);
                opencode::apply(&mut recent, &known);
                let mut value = snapshot_json(
                    &view,
                    &shared.harnesses,
                    &recent,
                    &known,
                    all,
                    &shared.options.cwd,
                );
                // Whether the OpenCode server that dashboard reads was reachable on this pass.
                value["opencodeConnected"] = json!(opencode_online);
                let rows = view.runs.into_iter().chain(recent).collect();
                Some((value, rows))
            }
            Err(error) => {
                let mut live = lock(&shared.live);
                live.snapshot["warnings"] = json!([{
                    "code": error.code,
                    "message": error.message,
                    "next": error.next,
                }]);
                None
            }
        };
        let mut live = lock(&shared.live);
        live.known = known;
        if let Some((value, rows)) = snapshot
            && live.all == all
        {
            live.snapshot = value;
            live.snapshot["settingsVersion"] = json!(live.settings_version);
            live.rows = rows;
            live.version += 1;
            shared.changed.notify_all();
        }
        live.refresh = false;
        let wait = if shared.idle.load(Ordering::Relaxed) {
            IDLE_REFRESH
        } else {
            REFRESH
        };
        let (mut live, _) = shared
            .changed
            .wait_timeout_while(live, wait, |live| !live.refresh)
            .unwrap_or_else(|error| error.into_inner());
        live.refresh = false;
    }
}

/// How many older runs the page shows when no run is recent.
const RECENT: usize = 3;

/// The newest runs that the snapshot hides as older, newest first.
fn recent_runs(shared: &Shared, at: u64) -> Vec<Row> {
    let Ok(view) = super::collect(
        &shared.options.cwd,
        shared.options.list.as_deref(),
        true,
        at,
    ) else {
        return Vec::new();
    };
    let mut rows: Vec<Row> = view
        .runs
        .into_iter()
        .filter(|row| row.placeholder.is_none())
        .collect();
    let when = |row: &Row| {
        row.times
            .finished
            .or(row.times.stopped)
            .unwrap_or(row.times.last_event)
    };
    rows.sort_by_key(|row| std::cmp::Reverse(when(row)));
    rows.truncate(RECENT);
    rows
}

/// How often the server looks at the settings files.
const SETTINGS_CHECK: Duration = Duration::from_secs(3);

/// The modified time and size of each settings file: the personal file and the
/// `.adlc/config.json` of each repository's main checkout. Only a change leads to a read.
fn settings_files(shared: &Shared) -> Vec<(PathBuf, Option<(SystemTime, u64)>)> {
    let commons: Vec<PathBuf> = lock(&shared.live).snapshot["repos"]
        .as_array()
        .map(|repos| {
            repos
                .iter()
                .filter_map(|repo| repo["commonDir"].as_str().map(PathBuf::from))
                .collect()
        })
        .unwrap_or_default();
    let mut files: Vec<PathBuf> = crate::settings::personal_file().into_iter().collect();
    for common in commons {
        if let Some((top, _)) = super::worktrees(&common).into_iter().next() {
            files.push(top.join(".adlc").join("config.json"));
        }
    }
    files
        .into_iter()
        .map(|file| {
            let stamp = std::fs::metadata(&file)
                .ok()
                .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
            (file, stamp)
        })
        .collect()
}

/// Count a change of the settings, so the page reloads them.
fn settings_changed(shared: &Shared) {
    let mut live = lock(&shared.live);
    live.settings_version += 1;
    let version = live.settings_version;
    live.snapshot["settingsVersion"] = json!(version);
    live.version += 1;
    shared.changed.notify_all();
}

fn settings_watch(shared: &Shared) {
    let mut last = settings_files(shared);
    loop {
        thread::sleep(SETTINGS_CHECK);
        let now = settings_files(shared);
        if now != last {
            last = now;
            settings_changed(shared);
        }
    }
}

fn refresh_soon(shared: &Shared) {
    lock(&shared.live).refresh = true;
    shared.changed.notify_all();
}

/// The marker, the label and the group of the page for a state.
fn marker(state: State) -> (&'static str, &'static str) {
    match state {
        State::Waiting => ("ask", "Needs you"),
        State::Failed => ("fail", "Failed"),
        State::Stalled => ("fail", "Stalled"),
        State::Starting => ("work", "Starting"),
        State::Working => ("work", "Working"),
        State::Idle => ("idle", "Quiet"),
        State::Stopped => ("stop", "Stopped"),
        State::Done => ("done", "Done"),
        State::Abandoned => ("stop", "Abandoned"),
    }
}

/// Why `m` cannot send to `row`, or `None` when it can.
fn message_skip(row: &Row) -> Option<String> {
    let n = row.n;
    if row.harness == Some(crate::claude_code::HARNESS) {
        Some(format!("#{n} runs in Claude Code"))
    } else if row.status != crate::state::RunStatus::Open || row.state == State::Starting {
        Some(format!("#{n} is not open"))
    } else if row.session.gone == Some(true) || !opencode::plain_id(&row.session.open) {
        Some(format!("#{n} has no session to reach"))
    } else {
        None
    }
}

/// Whether OpenCode Desktop is installed. From version 2.4.4 it opens `opencode://session/<id>`.
fn opencode_app_installed() -> bool {
    cfg!(target_os = "macos")
        && (Path::new("/Applications/OpenCode.app").exists()
            || export::home().is_some_and(|home| home.join("Applications/OpenCode.app").exists()))
}

fn openchamber_installed() -> bool {
    if std::env::var_os("OPENCHAMBER_RUNTIME").is_some_and(|value| !value.is_empty()) {
        return true;
    }
    cfg!(target_os = "macos")
        && (Path::new("/Applications/OpenChamber.app").exists()
            || export::home()
                .is_some_and(|home| home.join("Applications/OpenChamber.app").exists()))
}

/// The desktop apps that can open a session from a link.
#[derive(Clone, Copy)]
struct Apps {
    openchamber: bool,
    opencode: bool,
}

fn run_json(
    row: &Row,
    titles: &BTreeMap<String, String>,
    used_in_openchamber: bool,
    now: u64,
    apps: Apps,
) -> Value {
    let mut value = serde_json::to_value(row).unwrap_or(Value::Null);
    let (mark, label) = marker(row.state);
    let title = row
        .session
        .title
        .clone()
        .or_else(|| titles.get(&row.session.open).cloned())
        .map(|title| super::chat::clean(&title).trim().to_owned())
        .filter(|title| !title.is_empty());
    let phase_name = row
        .step
        .as_ref()
        .map(|step| super::width::clean(&step.label));
    let phase = phase_name.as_deref().and_then(|label| {
        label
            .split_whitespace()
            .next()
            .filter(|first| {
                first.starts_with('P') && first[1..].chars().all(|c| c.is_ascii_digit())
            })
            .map(str::to_owned)
    });
    let skip = message_skip(row);
    let open_with = super::live::checked_open(row).map(|(open, _)| {
        if open.command[0] == super::claude_code::PROGRAM {
            "Claude"
        } else {
            "OpenCode"
        }
    });
    let opencode_run = row.harness != Some(crate::claude_code::HARNESS);
    value["title"] = json!(title);
    value["marker"] = json!(mark);
    value["label"] = json!(label);
    value["phase"] = json!(phase);
    value["phaseName"] = json!(phase_name);
    value["percent"] = json!(super::render::percentage(row).map(|p| p as u64));
    value["runTime"] = json!(super::render::run_time_cell(row, now));
    value["inStep"] = json!(super::render::clock_cell(row, now).0);
    value["canStop"] =
        json!(row.status == crate::state::RunStatus::Open && row.state != State::Starting);
    value["canResume"] =
        json!(row.status == crate::state::RunStatus::Stopped && row.folder.is_some());
    value["canDelete"] = json!(row.placeholder.is_none());
    value["canExport"] = json!(export::exportable(row));
    value["canMessage"] = json!(skip.is_none());
    value["messageSkip"] = json!(skip);
    value["openWith"] = json!(open_with);
    // A session that OpenChamber has used opens there. Another one opens in OpenCode Desktop,
    // or in OpenChamber when only OpenChamber is installed. While a led run waits for the owner,
    // the owner's prompt sits in the leader chat rather than the child run's chat.
    let open_target = if row.state == State::Waiting {
        row.session
            .leader
            .as_deref()
            .filter(|id| opencode::plain_id(id))
            .unwrap_or(&row.session.open)
    } else {
        &row.session.open
    };
    let linkable = opencode_run && opencode::plain_id(open_target);
    let in_openchamber = linkable && apps.openchamber && (used_in_openchamber || !apps.opencode);
    let in_opencode = linkable && apps.opencode && !in_openchamber;
    value["openchamber"] =
        json!(in_openchamber.then(|| format!("openchamber://session/{open_target}?host=local")));
    value["opencodeApp"] = json!(in_opencode.then(|| format!("opencode://session/{open_target}")));
    value["branchUrl"] = json!(row.branch_url);
    // Every chat that works for the run: the open session and the watched holder, ancestors and
    // children. Another view matches any of them to the run.
    let mut sessions: Vec<&str> = Vec::new();
    if !row.session.open.is_empty() {
        sessions.push(&row.session.open);
    }
    for id in &row.session.watch {
        if !id.is_empty() && !sessions.contains(&id.as_str()) {
            sessions.push(id);
        }
    }
    value["sessions"] = json!(sessions);
    // The pull request that the run's pull-request step recorded, when it has one.
    value["pullRequest"] = json!(recorded_pull_request(row));
    value
}

/// The pull request number and page URL from the run state, its `pull-request.json` or its
/// opened draft, as the row keeps them.
fn recorded_pull_request(row: &Row) -> Option<Value> {
    row.pull_request
        .as_ref()
        .map(|pr| json!({"url": pr.url, "number": pr.number}))
}

fn file_modified_ms(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let elapsed = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    u64::try_from(elapsed.as_millis()).ok()
}

/// The timeline of one run for the replay view: when it started, each step visit, the plan
/// approval, the pull request and how it ended, oldest first.
fn replay_json(row: &Row, now: u64) -> Value {
    let dir = crate::state::run_dir(&row.common_dir, &row.run);
    let entries: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let mut events: Vec<(u64, u8, Value)> = Vec::new();
    events.push((
        row.times.started,
        0,
        json!({"at": row.times.started, "kind": "start", "text": "Run started"}),
    ));
    for stats in crate::timing::step_stats(&entries, now) {
        let label =
            adlc_signals::steps::phase_label(&stats.step).unwrap_or_else(|| stats.step.clone());
        for round in &stats.rounds {
            if let Some(at) = round.started_at {
                let mut entry = json!({
                    "at": at,
                    "kind": "step",
                    "step": stats.step,
                    "text": label,
                });
                if let Some(ms) = round.wall_ms {
                    entry["durationMs"] = json!(ms);
                }
                events.push((at, 1, entry));
            }
        }
    }
    for line in &entries {
        if line["event"] == "plan-approved"
            && let Some(at) = line["ts"].as_u64()
        {
            events.push((
                at,
                2,
                json!({"at": at, "kind": "approval", "text": "Plan approved"}),
            ));
        }
        if line["event"] == "base-sync"
            && let Some(at) = line["ts"].as_u64()
        {
            let result = line["result"].as_str().unwrap_or_default();
            let text = match result {
                "updated" => "Run branch updated from the default branch",
                "current" => "Run branch is up to date with the default branch",
                "conflict" => "Run branch conflicts with the default branch",
                "resolved" => "Run branch conflict resolved",
                "skipped" => "Run branch update skipped",
                "failed" => "Run branch update failed",
                _ => "Run branch update",
            };
            let mut entry = json!({"at": at, "kind": "base-sync", "text": text});
            entry["result"] = json!(result);
            if let Some(ms) = line["ms"].as_u64() {
                entry["durationMs"] = json!(ms);
            }
            events.push((at, 2, entry));
        }
    }
    let pull_request_step_at = || {
        crate::timing::step_stats(&entries, now)
            .into_iter()
            .find(|stats| stats.step == "pull-request")
            .and_then(|stats| stats.rounds.first().and_then(|round| round.started_at))
    };
    let final_at = || {
        entries
            .iter()
            .find(|line| line["event"] == "pull-request")
            .and_then(|line| line["ts"].as_u64())
            .or_else(pull_request_step_at)
            .unwrap_or(row.times.last_event)
    };
    // The pull request exists from the draft that the run opens before review, or from the
    // pull-request step when the run has no draft.
    let team_draft = crate::team_review::stored(&dir).and_then(|review| review.draft);
    let early_draft = if team_draft.is_none() {
        crate::pull_request_step::early_draft::pull(&dir)
    } else {
        None
    };
    let draft = team_draft
        .map(|pull| (pull, "plan-review-opened", "plan-review.json"))
        .or_else(|| early_draft.map(|pull| (pull, "early-draft", "early-draft.json")));
    let final_pr = crate::state::PullRequestRef::read(&dir).or_else(|| row.pull_request.clone());
    if let Some((pull, event, file)) = &draft {
        let at = entries
            .iter()
            .find(|line| line["event"] == *event)
            .and_then(|line| line["ts"].as_u64())
            .or_else(|| file_modified_ms(&dir.join(file)))
            .unwrap_or_else(&final_at);
        events.push((
            at,
            3,
            json!({
                "at": at,
                "kind": "pr",
                "text": format!("Draft pull request #{} opened", pull.number),
                "url": pull.url,
            }),
        ));
    }
    let same_as_draft = draft.as_ref().is_some_and(|(pull, ..)| {
        final_pr
            .as_ref()
            .is_some_and(|pr| pr.number == pull.number && pr.url == pull.url)
    });
    if !same_as_draft && let Some(pr) = &final_pr {
        let at = final_at();
        events.push((
            at,
            3,
            json!({
                "at": at,
                "kind": "pr",
                "text": format!("Pull request #{} opened", pr.number),
                "url": pr.url,
            }),
        ));
    }
    let ending = match row.status {
        crate::state::RunStatus::Finished => row.times.finished.map(|at| (at, "Done")),
        crate::state::RunStatus::Stopped => row
            .times
            .stopped
            .or(Some(row.times.last_event))
            .map(|at| (at, "Stopped")),
        _ => None,
    };
    if let Some((at, text)) = ending {
        events.push((at, 4, json!({"at": at, "kind": "end", "text": text})));
    }
    events.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    json!({
        "ok": true,
        "run": row.run,
        "title": row.session.title,
        "entries": events.into_iter().map(|(_, _, value)| value).collect::<Vec<Value>>(),
    })
}

/// The logo of the repository in `cwd`: `mentimeter`, `none`, or a file in the repository.
fn logo(cwd: &Path) -> (String, Option<PathBuf>, Option<String>) {
    let Ok(repo) = crate::git::discover(cwd) else {
        return ("mentimeter".into(), None, None);
    };
    let config = repo.top.join(".adlc").join("config.json");
    let Some(value) = std::fs::read_to_string(&config)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|config| config["dashboard"]["logo"].as_str().map(str::to_owned))
    else {
        return ("mentimeter".into(), None, None);
    };
    match value.as_str() {
        "mentimeter" | "none" => (value, None, None),
        path => {
            let file = repo.top.join(path);
            let good = Path::new(path).is_relative()
                && !Path::new(path)
                    .components()
                    .any(|part| matches!(part, std::path::Component::ParentDir))
                && matches!(
                    file.extension().and_then(|ext| ext.to_str()),
                    Some("svg" | "png" | "webp" | "jpg" | "jpeg")
                )
                && std::fs::symlink_metadata(&file)
                    .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_LOGO);
            if good {
                ("custom".into(), Some(file), None)
            } else {
                (
                    "mentimeter".into(),
                    None,
                    Some(format!(
                        "The dashboard.logo file {path} is missing, too big, outside the repository or not an SVG, PNG, WebP or JPEG image, so the default logo shows. Fix dashboard.logo in .adlc/config.json."
                    )),
                )
            }
        }
    }
}

/// The harnesses installed on this computer, which can start a new request, in the order the
/// page offers them. The dashboard looks once, when it starts. OpenChamber comes first: it is
/// the default.
fn installed_harnesses() -> Value {
    let all = [
        ("openchamber", "OpenChamber", openchamber_installed()),
        (
            "opencode",
            "OpenCode",
            on_path("opencode") || opencode_app_installed(),
        ),
        ("claude", "Claude Code", on_path("claude")),
    ];
    Value::Array(
        all.into_iter()
            .filter(|(_, _, installed)| *installed)
            .map(|(id, label, _)| json!({"id": id, "label": label}))
            .collect(),
    )
}

fn snapshot_json(
    view: &super::Dashboard,
    harnesses: &Value,
    recent: &[Row],
    infos: &BTreeMap<String, opencode::Info>,
    all: bool,
    cwd: &Path,
) -> Value {
    let titles = opencode::titles(infos);
    let apps = Apps {
        openchamber: openchamber_installed(),
        opencode: opencode_app_installed(),
    };
    let to_json = |row: &Row| {
        let used = infos
            .get(&row.session.open)
            .and_then(|info| info.openchamber)
            .unwrap_or(false);
        run_json(row, &titles, used, view.now, apps)
    };
    let runs: Vec<Value> = view.runs.iter().map(to_json).collect();
    let recent: Vec<Value> = recent.iter().map(to_json).collect();
    let mut warnings = serde_json::to_value(&view.warnings).unwrap_or(json!([]));
    let (logo, _, problem) = logo(cwd);
    if let (Some(problem), Some(list)) = (problem, warnings.as_array_mut()) {
        list.push(json!({"code": "dashboard-logo", "message": problem, "next": ""}));
    }
    json!({
        "ok": true,
        "version": view.version,
        "now": view.now,
        "all": all,
        "warnings": warnings,
        "repos": view
            .repos
            .iter()
            .map(|repo| {
                let mut value = serde_json::to_value(repo).unwrap_or(Value::Null);
                value["temporary"] = json!(super::repos::temporary(&repo.common_dir));
                value
            })
            .collect::<Vec<_>>(),
        "groups": view.groups,
        "hidden": view.hidden,
        "runs": runs,
        "recent": recent,
        "harnesses": harnesses,
        "logo": logo,
        "platform": std::env::consts::OS,
    })
}

struct Request {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match std::str::from_utf8(&bytes[i + 1..i + 3])
                    .ok()
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                {
                    Some(byte) => {
                        out.push(byte);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The Stats page numbers from the committed run records, cached for a minute per query.
fn stats_reply(shared: &Shared, query: &BTreeMap<String, String>) -> Value {
    let days = match query.get("days").map(String::as_str) {
        Some("30") => 30,
        _ => 7,
    };
    let me = query.get("scope").map(String::as_str) != Some("all");
    let wanted = query.get("repo").filter(|repo| !repo.is_empty());
    let key = format!("{days}|{me}|{}", wanted.map(String::as_str).unwrap_or(""));
    if let Some((at, value)) = lock(&shared.stats_cache).get(&key)
        && adlc_base::clock::since(*at).as_secs() < 60
    {
        return value.clone();
    }
    let repos_json = lock(&shared.live).snapshot["repos"].clone();
    let mut repos: Vec<(String, PathBuf)> = Vec::new();
    let mut emails: BTreeMap<String, String> = BTreeMap::new();
    for repo in repos_json.as_array().into_iter().flatten() {
        if repo["found"] != true {
            continue;
        }
        let Some(common) = repo["commonDir"].as_str().map(PathBuf::from) else {
            continue;
        };
        if wanted.is_some_and(|wanted| wanted.as_str() != common.to_string_lossy()) {
            continue;
        }
        // Temporary folders belong to tests and evals, so only an explicit query counts them.
        if wanted.is_none() && repo["temporary"] == true {
            continue;
        }
        let Some((top, _)) = super::worktrees(&common).into_iter().next() else {
            continue;
        };
        let name = repo["name"].as_str().unwrap_or_default().to_owned();
        let email = with_repository_lookup(shared.outside_clone, &top, || {
            crate::git::git_read(&top, &["config", "--get", "user.email"])
        });
        if let Ok(email) = email {
            let email = email.trim().to_ascii_lowercase();
            if !email.is_empty() {
                emails.insert(name.clone(), email);
            }
        }
        repos.push((name, top));
    }
    let value = super::stats::compute(&repos, days, me, &emails, now(), shared.outside_clone);
    lock(&shared.stats_cache).insert(key, (adlc_base::clock::now(), value.clone()));
    value
}

fn read_request(stream: &mut TcpStream) -> io::Result<Request> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut head = Vec::new();
    loop {
        let mut line = Vec::new();
        let read = reader
            .by_ref()
            .take(MAX_HEAD as u64)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "closed"));
        }
        head.extend_from_slice(&line);
        if head.len() > MAX_HEAD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "head too big"));
        }
        if line == b"\r\n" || line == b"\n" {
            break;
        }
    }
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.lines();
    let first = lines.next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let query = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect();
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|length| length.parse().ok())
        .unwrap_or(0);
    if length > MAX_BODY {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "body too big"));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Request {
        method,
        path: path.to_owned(),
        query,
        headers,
        body,
    })
}

fn respond(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    extra: &[(&str, String)],
) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\n",
        body.len()
    );
    for (key, value) in extra {
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn respond_json(stream: &mut TcpStream, status: u16, value: &Value) -> io::Result<()> {
    respond(
        stream,
        status,
        "application/json; charset=utf-8",
        value.to_string().as_bytes(),
        &[],
    )
}

const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src https://static.mentimeter.com; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn asset(shared: &Shared, name: &str, built_in: &'static str) -> Vec<u8> {
    shared
        .assets
        .as_ref()
        .and_then(|folder| std::fs::read(folder.join(name)).ok())
        .unwrap_or_else(|| built_in.as_bytes().to_vec())
}

fn handle(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let request = match read_request(&mut stream) {
        Ok(request) => request,
        Err(_) => return Ok(()),
    };
    // Only this address may name the server, so a page of another site that points its own
    // name at 127.0.0.1 cannot read the replies.
    let allowed_hosts = [
        format!("127.0.0.1:{}", shared.port),
        format!("localhost:{}", shared.port),
    ];
    if !request
        .headers
        .get("host")
        .is_some_and(|host| allowed_hosts.contains(host))
    {
        return respond(&mut stream, 403, "text/plain", b"Unknown host.", &[]);
    }
    if request.method == "POST" {
        let origin_ok = request.headers.get("origin").is_some_and(|origin| {
            allowed_hosts
                .iter()
                .any(|host| origin == &format!("http://{host}"))
        });
        if !origin_ok {
            return respond(&mut stream, 403, "text/plain", b"Unknown origin.", &[]);
        }
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", path)
            if path == "/"
                || path == "/stats"
                || path == "/settings"
                || path.starts_with("/settings/") =>
        {
            let body = asset(shared, "index.html", INDEX);
            return respond(
                &mut stream,
                200,
                "text/html; charset=utf-8",
                &body,
                &[("Content-Security-Policy", PAGE_POLICY.into())],
            );
        }
        ("GET", "/app.js") => {
            let body = asset(shared, "app.js", APP_JS);
            return respond(
                &mut stream,
                200,
                "text/javascript; charset=utf-8",
                &body,
                &[],
            );
        }
        ("GET", "/theme.js") => {
            let body = asset(shared, "theme.js", THEME_JS);
            return respond(
                &mut stream,
                200,
                "text/javascript; charset=utf-8",
                &body,
                &[],
            );
        }
        ("GET", "/app.css") => {
            let body = asset(shared, "app.css", APP_CSS);
            return respond(&mut stream, 200, "text/css; charset=utf-8", &body, &[]);
        }
        ("GET", "/logo") => {
            let (_, file, _) = logo(&shared.options.cwd);
            return match file.and_then(|file| Some((std::fs::read(&file).ok()?, file))) {
                Some((bytes, file)) => {
                    let kind = match file.extension().and_then(|ext| ext.to_str()) {
                        Some("svg") => "image/svg+xml",
                        Some("png") => "image/png",
                        Some("webp") => "image/webp",
                        _ => "image/jpeg",
                    };
                    respond(
                        &mut stream,
                        200,
                        kind,
                        &bytes,
                        &[(
                            "Content-Security-Policy",
                            "default-src 'none'; style-src 'unsafe-inline'".into(),
                        )],
                    )
                }
                None => respond(&mut stream, 404, "text/plain", b"No logo.", &[]),
            };
        }
        ("POST", "/api/session") => {
            let code = serde_json::from_slice::<Value>(&request.body)
                .ok()
                .and_then(|body| body["code"].as_str().map(str::to_owned))
                .unwrap_or_default();
            let mut codes = lock(&shared.codes);
            return match codes.iter().position(|known| same(known, &code)) {
                Some(index) => {
                    codes.remove(index);
                    respond_json(&mut stream, 200, &json!({"token": shared.token}))
                }
                None => respond_json(
                    &mut stream,
                    403,
                    &json!({"error": "This link was used already or is old. Type o and Enter in the terminal that runs adlc-next dashboard for a new link."}),
                ),
            };
        }
        _ => {}
    }
    let authorized = request
        .headers
        .get("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|token| same(token, &shared.token));
    if !authorized {
        return respond_json(
            &mut stream,
            401,
            &json!({"error": "The page is not signed in. Type o and Enter in the terminal that runs adlc-next dashboard for a new link."}),
        );
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/settings") => {
            // With `repo`, the view is the one of that registered repository's checkout, so
            // the Repository and Locked labels name the right repository. Other folders are refused.
            let cwd = match request.query.get("repo").filter(|repo| !repo.is_empty()) {
                None => shared.options.cwd.clone(),
                Some(wanted) => {
                    let known =
                        lock(&shared.live).snapshot["repos"]
                            .as_array()
                            .is_some_and(|repos| {
                                repos
                                    .iter()
                                    .any(|repo| repo["commonDir"].as_str() == Some(wanted.as_str()))
                            });
                    let top = if known {
                        super::worktrees(&PathBuf::from(wanted))
                            .into_iter()
                            .next()
                            .map(|(top, _)| top)
                    } else {
                        None
                    };
                    match top {
                        Some(top) => top,
                        None => {
                            return respond_json(
                                &mut stream,
                                404,
                                &json!({"error": "No such repository."}),
                            );
                        }
                    }
                }
            };
            let reply =
                crate::settings::list(&cwd).unwrap_or_else(|error| error.for_owner().to_json());
            respond_json(&mut stream, 200, &reply)
        }
        ("POST", "/api/settings") => {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let key = body["key"].as_str().unwrap_or_default();
            // A null value returns the setting to its default; text and options are answers.
            let result = match &body["value"] {
                Value::Null => crate::settings::unset(&shared.options.cwd, key),
                Value::String(text) => crate::settings::set(&shared.options.cwd, key, text),
                other => crate::settings::set(&shared.options.cwd, key, &other.to_string()),
            };
            let reply = result.unwrap_or_else(|error| error.for_owner().to_json());
            settings_changed(shared);
            let settings = crate::settings::list(&shared.options.cwd)
                .unwrap_or_else(|error| error.for_owner().to_json());
            respond_json(
                &mut stream,
                200,
                &json!({"ok": reply["ok"] == true, "result": reply, "settings": settings}),
            )
        }
        ("GET", "/api/settings/repository") => {
            let wanted = request.query.get("repo").cloned().unwrap_or_default();
            let repo = lock(&shared.live).snapshot["repos"]
                .as_array()
                .and_then(|repos| {
                    repos
                        .iter()
                        .find(|repo| repo["commonDir"].as_str() == Some(wanted.as_str()))
                        .cloned()
                });
            let Some(repo) = repo else {
                return respond_json(&mut stream, 404, &json!({"error": "No such repository."}));
            };
            let common = PathBuf::from(&wanted);
            let Some(top) = super::worktrees(&common)
                .into_iter()
                .next()
                .map(|(top, _)| top)
            else {
                return respond_json(
                    &mut stream,
                    404,
                    &json!({"error": "The repository has no checkout on this computer."}),
                );
            };
            let name = repo["name"].as_str().unwrap_or_default();
            let view = with_repository_lookup(shared.outside_clone, &top, || {
                super::repo_settings::view(&top, name)
            });
            respond_json(&mut stream, 200, &view)
        }
        ("POST", "/api/settings/repository/preview") => {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let wanted = body["repo"].as_str().unwrap_or_default().to_owned();
            let repo = lock(&shared.live).snapshot["repos"]
                .as_array()
                .and_then(|repos| {
                    repos
                        .iter()
                        .find(|repo| repo["commonDir"].as_str() == Some(wanted.as_str()))
                        .cloned()
                });
            let Some(repo) = repo else {
                return respond_json(&mut stream, 404, &json!({"error": "No such repository."}));
            };
            let Some(top) = super::worktrees(&PathBuf::from(&wanted))
                .into_iter()
                .next()
                .map(|(top, _)| top)
            else {
                return respond_json(
                    &mut stream,
                    404,
                    &json!({"error": "The repository has no checkout on this computer."}),
                );
            };
            let name = repo["name"].as_str().unwrap_or_default();
            let preview = with_repository_lookup(shared.outside_clone, &top, || {
                super::repo_settings::preview(&top, name, &body["patch"])
            });
            respond_json(&mut stream, 200, &preview)
        }
        ("GET", "/api/stats") => {
            let reply = stats_reply(shared, &request.query);
            respond_json(&mut stream, 200, &reply)
        }
        ("GET", "/api/snapshot") => {
            let snapshot = lock(&shared.live).snapshot.clone();
            respond_json(&mut stream, 200, &snapshot)
        }
        ("POST", "/api/idle") => {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let idle = body["idle"].as_bool().unwrap_or(false);
            shared.idle.store(idle, Ordering::Relaxed);
            if !idle {
                refresh_soon(shared);
            }
            respond_json(&mut stream, 200, &json!({"ok": true, "idle": idle}))
        }
        ("GET", "/api/replay") => {
            let Some(row) = find(shared, request.query.get("run")) else {
                return respond_json(&mut stream, 404, &json!({"error": "No such run."}));
            };
            let now = lock(&shared.live).snapshot["now"]
                .as_u64()
                .unwrap_or_else(now);
            respond_json(&mut stream, 200, &replay_json(&row, now))
        }
        ("GET", "/api/feedback") => {
            let Some(row) = find(shared, request.query.get("run")) else {
                return respond_json(&mut stream, 404, &json!({"error": "No such run."}));
            };
            respond_json(&mut stream, 200, &feedback_json(&row))
        }
        ("GET", "/api/why") => {
            let Some(row) = find(shared, request.query.get("run")) else {
                return respond_json(&mut stream, 404, &json!({"error": "No such run."}));
            };
            respond_json(&mut stream, 200, &why_json(&row))
        }
        ("GET", "/api/events") => events(stream, shared),
        ("POST", "/api/prefs") => {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            if let Some(all) = body["all"].as_bool() {
                let mut live = lock(&shared.live);
                live.all = all;
                live.refresh = true;
                shared.changed.notify_all();
            }
            respond_json(&mut stream, 200, &json!({"ok": true}))
        }
        ("GET", "/api/chat") => {
            let Some(row) = find(shared, request.query.get("run")) else {
                return respond_json(&mut stream, 404, &json!({"error": "No such run."}));
            };
            let limit = request
                .query
                .get("limit")
                .and_then(|limit| limit.parse().ok())
                .unwrap_or(20);
            let cursor = request.query.get("cursor").filter(|c| !c.is_empty());
            match web_chat::load(&row, cursor.map(String::as_str), limit) {
                Some(page) => respond_json(&mut stream, 200, &json!(page)),
                None => respond_json(
                    &mut stream,
                    200,
                    &json!({"messages": [], "older": null, "error": "The chat is not available. For an OpenCode run, check that OpenCode runs."}),
                ),
            }
        }
        ("GET", "/api/export") => {
            let Some(row) = find(shared, request.query.get("run")) else {
                return respond_json(&mut stream, 404, &json!({"error": "No such run."}));
            };
            match export::content(&row) {
                Ok(value) => {
                    let name = export::file_name(
                        row.session.title.as_deref(),
                        &row.run,
                        &export::stamp_now(),
                    );
                    let body = serde_json::to_vec_pretty(&value).unwrap_or_default();
                    respond(
                        &mut stream,
                        200,
                        "application/json; charset=utf-8",
                        &body,
                        &[(
                            "Content-Disposition",
                            format!("attachment; filename=\"{name}\""),
                        )],
                    )
                }
                Err(error) => respond_json(&mut stream, 400, &json!({"error": error})),
            }
        }
        ("POST", "/api/action") => {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let (ok, message, open) = if body["action"] == "new" {
                new_request(shared, &body)
            } else {
                let (ok, message) = action(shared, &body);
                (ok, message, None)
            };
            refresh_soon(shared);
            respond_json(
                &mut stream,
                200,
                &json!({"ok": ok, "message": message, "open": open}),
            )
        }
        _ => respond_json(&mut stream, 404, &json!({"error": "Not found."})),
    }
}

/// The pull request feedback of `row`: CI failures with a short log excerpt, conflicts, pending
/// checks, reviews, comments and bot findings, and the run's own unfixed findings. The answer is
/// the feedback reply, or the refusal of a run without a pull request or GitHub read access.
fn feedback_json(row: &Row) -> Value {
    let Some(top) = super::worktrees(&row.common_dir)
        .into_iter()
        .next()
        .map(|(top, _)| top)
    else {
        return crate::refusal::Refusal::new(
            "no-repository",
            "The repository has no checkout on this computer.",
            "Open the repository on this computer, then retry.",
        )
        .to_json();
    };
    crate::feedback::read(&top, Some(&row.run)).unwrap_or_else(|error| error.to_json())
}

/// Why the run is at its open step and what changed its course since approval: the step's
/// explanation, the recorded signals with their reasons, the signals and approvals added after
/// absence-or-approval and the feedback rounds, from the run's state and log.
fn why_json(row: &Row) -> Value {
    let dir = crate::state::run_dir(&row.common_dir, &row.run);
    let entries: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let mut reply = json!({"ok": true, "run": row.run});
    if let Some(step) = row.step.as_ref() {
        let why = crate::cli_support::step_table()
            .ok()
            .and_then(|table| {
                table
                    .index_of(&step.id)
                    .map(|index| table.steps()[index].why)
            })
            .unwrap_or_default();
        reply["step"] = json!({"id": step.id, "label": step.label, "why": why});
    }
    if let Some(spec) = spec_of(row, &dir) {
        reply["spec"] = spec;
    }
    let signals = crate::signals::load(&dir)
        .ok()
        .flatten()
        .map(|run| json!(run.signals))
        .unwrap_or_else(|| json!([]));
    reply["signals"] = signals;
    reply["addedAfterApproval"] = json!(crate::run_stats::added_after_approval(&entries));
    reply["reapprovals"] = json!(crate::run_stats::reapprovals(&entries));
    let rounds: Vec<Value> = entries
        .iter()
        .filter(|entry| {
            matches!(
                entry["event"].as_str(),
                Some("feedback-round" | "resolution-round")
            )
        })
        .map(|entry| {
            json!({
                "round": entry["round"],
                "items": entry["items"],
                "at": entry["ts"],
            })
        })
        .collect();
    reply["rounds"] = json!(rounds);
    reply
}

/// The run's spec file in its worktree and its GitHub page, when origin names a GitHub repository.
/// The path is relative to the repository root.
fn spec_of(row: &Row, dir: &Path) -> Option<Value> {
    if row.eval {
        return None;
    }
    let top = row.folder.as_deref()?;
    let folder = crate::state::folder_in_dir(dir, &row.run);
    let path = format!(".adlc/changes/{folder}/spec.md");
    if !top.join(&path).is_file() {
        return None;
    }
    let branch = row.branch.as_deref().filter(|branch| !branch.is_empty())?;
    let slug = super::github_slug(&row.common_dir)?;
    Some(json!({
        "path": path,
        "url": crate::openchamber::spec_link(&slug, branch, &folder),
    }))
}

fn find(shared: &Shared, run: Option<&String>) -> Option<Row> {
    let run = run?;
    lock(&shared.live)
        .rows
        .iter()
        .find(|row| &row.run == run)
        .cloned()
}

fn events(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_read_timeout(None)?;
    stream.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\nX-Content-Type-Options: nosniff\r\n\r\n",
    )?;
    let mut seen = 0;
    loop {
        let live = lock(&shared.live);
        let (live, timeout) = shared
            .changed
            .wait_timeout_while(live, Duration::from_secs(15), |live| live.version == seen)
            .unwrap_or_else(|error| error.into_inner());
        if timeout.timed_out() && live.version == seen {
            drop(live);
            stream.write_all(b": ping\n\n")?;
            stream.flush()?;
            continue;
        }
        seen = live.version;
        let data = live.snapshot.to_string();
        drop(live);
        stream.write_all(format!("event: snapshot\ndata: {data}\n\n").as_bytes())?;
        stream.flush()?;
    }
}

fn rows_of(shared: &Shared, body: &Value) -> Vec<Row> {
    let wanted: Vec<&str> = body["runs"]
        .as_array()
        .map(|runs| runs.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    lock(&shared.live)
        .rows
        .iter()
        .filter(|row| wanted.contains(&row.run.as_str()))
        .cloned()
        .collect()
}

/// Run one action that the owner clicked. Returns whether it worked and the result line.
fn action(shared: &Shared, body: &Value) -> (bool, String) {
    let eval = shared.options.eval.as_ref();
    let rows = rows_of(shared, body);
    let text = body["text"].as_str().unwrap_or_default().trim().to_owned();
    match body["action"].as_str().unwrap_or_default() {
        "stop" => {
            let rows: Vec<Row> = rows
                .into_iter()
                .filter(|row| {
                    row.status == crate::state::RunStatus::Open && row.state != State::Starting
                })
                .collect();
            if rows.is_empty() {
                return (false, "No open run to stop.".into());
            }
            (true, actions::stop_all(&rows, eval))
        }
        "delete" => {
            let rows: Vec<Row> = rows
                .into_iter()
                .filter(|row| row.placeholder.is_none())
                .collect();
            if rows.is_empty() {
                return (false, "No saved run to delete.".into());
            }
            // The page numbers runs again after a delete, so the result names no numbers.
            let (deleted, failed) = actions::delete_each(&rows, eval);
            let mut message = match deleted.len() {
                0 => "Deleted nothing.".to_owned(),
                1 => "Deleted 1 run.".to_owned(),
                n => format!("Deleted {n} runs."),
            };
            if let Some((row, error)) = failed.first() {
                let name = row.branch.as_deref().unwrap_or(&row.run);
                message.push_str(&format!(" Not deleted: {name}: {error}"));
            }
            (failed.is_empty(), message)
        }
        "message" => {
            if text.is_empty() {
                return (false, "Type a message first.".into());
            }
            let (rows, skipped): (Vec<Row>, Vec<Row>) = rows
                .into_iter()
                .partition(|row| message_skip(row).is_none());
            let skipped: Vec<String> = skipped.iter().filter_map(message_skip).collect();
            if rows.is_empty() {
                return (
                    false,
                    format!("No message to send: {}.", skipped.join(", ")),
                );
            }
            (true, actions::message_all(&rows, &text, &skipped))
        }
        "resume" => match rows.as_slice() {
            [row] if row.status == crate::state::RunStatus::Stopped => {
                match actions::resume_confirmed(row) {
                    Ok(()) => (true, format!("Resumed run #{}.", row.n)),
                    Err(error) => (false, error),
                }
            }
            _ => (false, "Choose one stopped run to resume.".into()),
        },
        "open" => match rows.as_slice() {
            [row] => match open_terminal(row) {
                Ok(message) => (true, message),
                Err(error) => (false, error),
            },
            _ => (false, "Choose one run to open.".into()),
        },
        _ => (false, "Unknown action.".into()),
    }
}

/// The most characters that a `claude-cli://open` link can type into Claude Code.
const CLAUDE_PROMPT_MOST: usize = 5000;

/// Percent-encode `text` for a URL query value.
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

/// Start a new request in the harness that the owner chose. Returns whether it worked, the
/// result line and a link that opens the new session in its app.
///
/// - `opencode` and `openchamber`: the OpenCode server starts a session in the repository's main
///   checkout and runs `/adlc-next <text>` in it. The link opens that session in OpenCode
///   Desktop or OpenChamber.
/// - `claude`: Claude Code has no server, so the link opens Claude Code in a terminal, in the
///   main checkout, with `/adlc-next <text>` typed. The owner presses Enter there.
fn new_request(shared: &Shared, body: &Value) -> (bool, String, Option<String>) {
    let text = body["text"].as_str().unwrap_or_default().trim().to_owned();
    if text.is_empty() {
        return (false, "Type the request first.".into(), None);
    }
    let Some(common) = body["repo"].as_str().map(PathBuf::from) else {
        return (false, "Choose a repository first.".into(), None);
    };
    let known = lock(&shared.live).snapshot["repos"]
        .as_array()
        .is_some_and(|repos| {
            repos
                .iter()
                .any(|repo| repo["commonDir"].as_str() == common.to_str())
        });
    if !known {
        return (
            false,
            "That repository is not on the dashboard.".into(),
            None,
        );
    }
    let harness = body["harness"].as_str().unwrap_or("openchamber");
    let installed = shared.harnesses.as_array().is_some_and(|list| {
        list.iter()
            .any(|known| known["id"].as_str() == Some(harness))
    });
    if !installed {
        return (
            false,
            "That harness is not installed on this computer. Choose another one.".into(),
            None,
        );
    }
    match harness {
        "claude" => {
            let folder = match actions::fresh_main_checkout(&common) {
                Ok(folder) => folder,
                Err(error) => return (false, error, None),
            };
            let prompt = format!("/adlc-next {text}");
            if prompt.chars().count() > CLAUDE_PROMPT_MOST {
                return (
                    false,
                    format!(
                        "The request is too long for a Claude Code link: it takes at most {CLAUDE_PROMPT_MOST} characters. Shorten it, or start it in OpenCode."
                    ),
                    None,
                );
            }
            let link = format!(
                "claude-cli://open?cwd={}&q={}",
                query_value(&folder.to_string_lossy()),
                query_value(&prompt)
            );
            (
                true,
                "Opening Claude Code in a terminal with your request typed. Press Enter there to start it.".into(),
                Some(link),
            )
        }
        harness => match actions::start_request(&common, &text) {
            Ok((id, _)) => {
                let (app, link) = if harness == "openchamber" {
                    (
                        "OpenChamber",
                        Some(format!("openchamber://session/{id}?host=local")),
                    )
                } else {
                    (
                        "OpenCode",
                        opencode_app_installed().then(|| format!("opencode://session/{id}")),
                    )
                };
                (
                    true,
                    format!(
                        "Started the request in a new session. Open it in {app} to follow it; the run shows here once ADLC saves it."
                    ),
                    link,
                )
            }
            Err(error) => (
                false,
                format!("Could not start the request: {error}."),
                None,
            ),
        },
    }
}

/// Whether `program` is on the `PATH`.
fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|folder| folder.join(program).is_file())
    })
}

fn applescript_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Open a terminal window that runs the session's fixed open command in the run's folder.
fn open_terminal(row: &Row) -> Result<String, String> {
    let command = super::live::open_command(row).ok_or_else(|| {
        format!(
            "Run #{} has no session that this computer can open. Check the run's session and worktree.",
            row.n
        )
    })?;
    let tool = if row.harness == Some(crate::claude_code::HARNESS) {
        "Claude Code"
    } else {
        "OpenCode"
    };
    let status = if cfg!(target_os = "macos") {
        let program = std::env::var("TERM_PROGRAM").unwrap_or_default();
        let iterm = program == "iTerm.app"
            || (program != "Apple_Terminal" && Path::new("/Applications/iTerm.app").exists());
        let script = if iterm {
            format!(
                "tell application \"iTerm\"\nactivate\nset newWindow to (create window with default profile)\ntell current session of newWindow to write text {}\nend tell",
                applescript_string(&command)
            )
        } else {
            format!(
                "tell application \"Terminal\"\nactivate\ndo script {}\nend tell",
                applescript_string(&command)
            )
        };
        std::process::Command::new("osascript")
            .arg("-e")
            .arg(script)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
    } else if cfg!(windows) {
        return Err(format!(
            "Opening a terminal is not available on Windows yet. Run this in a terminal: {command}"
        ));
    } else {
        std::process::Command::new("x-terminal-emulator")
            .args(["-e", "sh", "-c"])
            .arg(&command)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| std::process::ExitStatus::default())
    };
    match status {
        Ok(status) if status.success() => Ok(format!("Opened run #{} in {tool}.", row.n)),
        _ => Err(format!(
            "Could not open a terminal. Run this in a terminal: {command}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_in_token_outlives_a_restart_only_from_a_private_file() {
        // (what the file holds, its mode, whether the token stays)
        let kept = "ab".repeat(32);
        for (text, mode, stays) in [
            (Some(kept.as_str()), 0o600, true),
            (Some(kept.as_str()), 0o644, false),
            (Some("not a token"), 0o600, false),
            (None, 0o600, false),
        ] {
            let dir = crate::testutil::temp_dir("dashboard-token");
            let file = dir.join("dashboard-token");
            if let Some(text) = text {
                std::fs::write(&file, text).unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
                }
                #[cfg(not(unix))]
                let _ = mode;
            }
            let token = token_in(&dir).unwrap();
            if cfg!(unix) || mode == 0o600 {
                assert_eq!(token == kept, stays, "{text:?} {mode:o}");
            }
            // The next start reads the same token back.
            assert_eq!(token_in(&dir).unwrap(), token, "{text:?} {mode:o}");
        }
    }

    #[test]
    fn secrets_compare_in_full() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "abcd"));
        assert_eq!(percent_decode("a%2Fb+c"), "a/b c");
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn a_led_run_carries_its_leader_and_points_waiting_links_there() {
        let top = crate::testutil::temp_repo("dashboard-session-leader");
        let common = crate::git::discover(&top).unwrap().common_dir;
        let run = "T-00000000000000000000000009";
        let dir = crate::state::run_dir(&common, run);
        std::fs::create_dir_all(&dir).unwrap();
        crate::state::record_leader(&common, "ses_child", "ses_leader").unwrap();
        let apps = Apps {
            openchamber: true,
            opencode: false,
        };
        for (waiting_for, expected_link) in [
            ("owner", "openchamber://session/ses_leader?host=local"),
            ("agent", "openchamber://session/ses_child?host=local"),
        ] {
            let st: crate::state::RunState = serde_json::from_value(json!({
                "run": run,
                "request": "Synthetic led run",
                "branch": "feat/led",
                "session": "ses_child",
                "open": 0,
                "status": "open",
                "flail": {},
                "waiting_for": waiting_for,
                "questions": [],
                "answers": []
            }))
            .unwrap();
            crate::state::save_atomic(&dir, &st).unwrap();
            std::fs::write(dir.join("step-table.json"), r#"{"steps":["plan","build"]}"#).unwrap();
            std::fs::write(
                dir.join("log.jsonl"),
                format!(
                    "{}\n",
                    json!({"ts": 1000, "request": {"op": "start"}, "reply": {"ok": true, "step": "plan"}})
                ),
            )
            .unwrap();

            let view = super::super::collect(&top, None, true, 2000).unwrap();
            let row = view.runs.iter().find(|r| r.run == run).unwrap();
            assert_eq!(row.session.open, "ses_child");
            assert_eq!(row.session.leader.as_deref(), Some("ses_leader"));
            assert!(!row.session.watch.contains(&"ses_leader".to_owned()));

            let out = run_json(row, &BTreeMap::new(), true, 2000, apps);
            assert_eq!(out["session"]["leader"], "ses_leader", "{out}");
            assert_eq!(out["openchamber"], expected_link, "{waiting_for}: {out}");
        }
    }
}
