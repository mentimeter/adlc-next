//! A read-only diagnostic bundle for a tester report.
//!
//! The bundle is filed in a public repository. So it holds no branch name, title or request text, which can name
//! private work in the repository where the run happened. Each text field also replaces the branch names, the run
//! folder and the local folders that it names with [`PRIVATE`].

use crate::{
    git,
    ids::is_ticket_id,
    state::{self, RunStatus, WaitingFor},
};
use serde_json::Value;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const FIELD_LIMIT: usize = 2_000;
const PRIVATE: &str = "<private>";
const EVENT_LIMIT: usize = 5;
const SECRET_ENV: [&str; 4] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "AI_GATEWAY_API_KEY",
    "ADLC_JUDGE_API_KEY",
];

pub fn bundle(cwd: &Path, run_id: Option<&str>) -> Result<String, String> {
    let known = adlc_evidence::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    render(cwd, run_id, &known)
        .map(|text| adlc_evidence::scrub(&text, &known))
        .map_err(|error| adlc_evidence::scrub(&error, &known))
}

fn render(cwd: &Path, run_id: Option<&str>, known: &[&str]) -> Result<String, String> {
    let repo = git::discover(cwd).ok();
    let branch = repo.as_ref().and_then(|repo| repo.branch.as_deref());
    let mut hide = Hide::new(known);
    hide.paths(adlc_paths::decide::home_folder());
    if let Some(repo) = &repo {
        hide.paths([repo.top.clone(), repo.common_dir.clone()]);
    }
    hide.branches(branch);
    let run = match run_id {
        Some(id) => {
            let run = repo
                .as_ref()
                .filter(|_| is_ticket_id(id))
                .and_then(|repo| state::load(&repo.common_dir, id).ok())
                .filter(|run| run.run == id);
            Some(run.ok_or_else(|| {
                let id = hide.field(id, FIELD_LIMIT);
                format!(
                    "There is no run {id} in this repository. Omit --run to report this branch's run, or run adlc-next dashboard to list runs."
                )
            })?)
        }
        None => repo
            .as_ref()
            .zip(branch)
            .and_then(|(repo, branch)| state::find_run(&repo.common_dir, branch))
            .filter(|run| is_ticket_id(&run.run)),
    };

    let mut text = format!(
        "adlc-next: adlc-next {}\nos: {} {}\nharness: {}\n",
        crate::version(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        harness(&hide)
    );
    if let Some((repo, run)) = repo.as_ref().zip(run.as_ref()) {
        let dir = state::run_dir(&repo.common_dir, &run.run);
        hide.paths([dir.clone()]);
        hide.branches(run.branch.as_deref());
        if run.folder() != run.run {
            hide.names.push((run.folder().to_owned(), true));
        }
        let step = state::step_id(&dir, run.open).unwrap_or_else(|| {
            if state::step_ids(&dir).is_some_and(|steps| run.open == steps.len()) {
                "finished".into()
            } else {
                "unknown".into()
            }
        });
        let status = match run.status {
            RunStatus::Open => "open",
            RunStatus::Finished => "finished",
            RunStatus::Stopped => "stopped",
        };
        let waiting = match run.waiting_for {
            WaitingFor::Agent => "agent",
            WaitingFor::Owner => "owner",
            WaitingFor::Ci => "ci",
            WaitingFor::Engineer => "engineer",
        };
        let step = hide.field(&step, FIELD_LIMIT);
        let (refusal, events) = read_log(&dir, &hide);
        let refusal = refusal.or_else(|| {
            let counted = run.counted_refusal.as_ref()?;
            Some([
                "unknown".into(),
                hide.field(&counted.message, FIELD_LIMIT),
                hide.field(&counted.next, FIELD_LIMIT),
            ])
        });
        writeln!(
            text,
            "run: {}\nstep: {step}\nstatus: {status}\nwaiting for: {waiting}",
            run.run
        )
        .unwrap();
        if let Some([code, message, next]) = refusal {
            writeln!(
                text,
                "last refusal: {code}\n  message: {message}\n  next: {next}"
            )
            .unwrap();
        } else {
            text.push_str("last refusal: none\n");
        }
        let conditions = run_conditions(&dir, run);
        if conditions.is_empty() {
            text.push_str("run conditions: unknown\n");
        } else {
            text.push_str("run conditions:\n");
            for line in conditions {
                writeln!(text, "  {line}").unwrap();
            }
        }
        writeln!(text, "log (last {EVENT_LIMIT} events):").unwrap();
        for event in events {
            writeln!(text, "  {event}").unwrap();
        }
    } else {
        writeln!(
            text,
            "run: none\nstep: unknown\nlast refusal: none\nlog (last {EVENT_LIMIT} events):"
        )
        .unwrap();
    }
    Ok(text)
}

/// What a report field must not show: secrets, and the private names of the run and the machine.
struct Hide<'a> {
    known: &'a [&'a str],
    /// Each name, and whether it names a folder. A folder match can go on with a path separator.
    names: Vec<(String, bool)>,
}

impl<'a> Hide<'a> {
    fn new(known: &'a [&'a str]) -> Self {
        Self {
            known,
            names: Vec::new(),
        }
    }

    /// Adds each folder in the forms a message can show it: as given, resolved, and with either path separator.
    fn paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            // A file system root, such as `/`, is part of every path and names nothing.
            if path.parent().is_none() {
                continue;
            }
            let resolved = std::fs::canonicalize(&path).ok();
            for path in std::iter::once(path).chain(resolved) {
                let text = path.to_string_lossy().into_owned();
                let slashes = text.replace('\\', "/");
                // Only Windows reads `\` as a separator; elsewhere it is part of a file name.
                let backslashes = cfg!(windows).then(|| text.replace('/', "\\"));
                for text in [text, slashes].into_iter().chain(backslashes) {
                    if !self.names.iter().any(|(name, _)| *name == text) {
                        self.names.push((text, true));
                    }
                }
            }
        }
    }

    /// Adds a branch name. A name of letters only, such as `main`, is also a common word: hiding it would
    /// hide that word in the message text too.
    fn branches(&mut self, branch: Option<&str>) {
        if let Some(branch) = branch.filter(|b| !b.chars().all(|c| c.is_ascii_alphabetic())) {
            self.names.push((branch.to_owned(), false));
        }
    }

    fn field(&self, text: &str, limit: usize) -> String {
        let mut text = adlc_evidence::scrub(text, self.known);
        let mut names: Vec<_> = self.names.iter().collect();
        // A longer name first, so that a run folder goes before the repository folder that holds it.
        names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        for (name, folder) in names {
            text = hide(&text, name, *folder);
        }
        display_field(&text, limit)
    }
}

/// Replaces each whole occurrence of `name` in `text` with [`PRIVATE`]. An occurrence is whole when no name
/// character joins it on either side. After a folder, a path separator starts a file in the folder.
fn hide(text: &str, name: &str, folder: bool) -> String {
    let joins = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(name) {
        let (before, after) = (&rest[..at], &rest[at + name.len()..]);
        let mut next = after.chars();
        let joined_before = before
            .chars()
            .next_back()
            .is_some_and(|c| joins(c) || c == '.');
        let joined_after = match next.next() {
            Some(c) if joins(c) => true,
            // A sentence can end right after a name; a file name goes on after the dot.
            Some('.') => next.next().is_some_and(joins),
            Some('/') if !folder => next.next().is_some_and(joins),
            _ => false,
        };
        out.push_str(before);
        if joined_before || joined_after {
            out.push_str(name);
        } else {
            out.push_str(PRIVATE);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn display_field(scrubbed: &str, limit: usize) -> String {
    let mut text = String::new();
    let mut chars = scrubbed.chars().peekable();
    let mut remaining = limit;
    while remaining > 0 {
        let Some(ch) = chars.next() else { break };
        if matches!(ch, '`' | '~') {
            let mut count = 1;
            while chars.next_if_eq(&ch).is_some() {
                count += 1;
            }
            let shown = count.min(remaining);
            // Apostrophes and hyphens cannot form Markdown fences.
            let replacement = if count >= 3 {
                if ch == '`' { '\'' } else { '-' }
            } else {
                ch
            };
            text.extend(std::iter::repeat_n(replacement, shown));
            remaining -= shown;
        } else {
            text.push(if ch.is_control() { ' ' } else { ch });
            remaining -= 1;
        }
    }
    text
}

fn read_log(dir: &Path, hide: &Hide) -> (Option<[String; 3]>, VecDeque<String>) {
    let field = |text: &str| hide.field(text, FIELD_LIMIT);
    let mut last_refusal = None;
    let mut events = VecDeque::with_capacity(EVENT_LIMIT);
    let Ok(log) = crate::state::read_log_tail(dir) else {
        return (last_refusal, events);
    };
    for entry in log
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    {
        let reply = &entry["reply"];
        let Some(ok) = reply["ok"].as_bool() else {
            continue;
        };
        let refusal = &reply["refusal"];
        if !ok
            && let (Some(code), Some(message), Some(next)) = (
                refusal["code"].as_str(),
                refusal["message"].as_str(),
                refusal["next"].as_str(),
            )
        {
            last_refusal = Some([code, message, next].map(field));
        }
        let Some(op) = entry["request"]["op"].as_str() else {
            continue;
        };
        let ts = match &entry["ts"] {
            Value::Number(ts) => ts.to_string(),
            Value::String(ts) => field(ts),
            _ => continue,
        };
        let step = reply["step"]
            .as_str()
            .or_else(|| entry["request"]["step"].as_str());
        let result = if ok { "ok" } else { "refused" };
        let code = (!ok).then(|| refusal["code"].as_str()).flatten();
        let mut event = format!("{ts} {}", field(op));
        for part in step.into_iter().chain([result]).chain(code) {
            write!(event, " {}", field(part)).unwrap();
        }
        if events.len() == EVENT_LIMIT {
            events.pop_front();
        }
        events.push_back(event);
    }
    (last_refusal, events)
}

/// The run conditions of each step, from `host.jsonl` and the usage log (contract §7.2, "Run
/// conditions"): the load for each CPU and the other runs when the step opened, and the
/// output speed of its model messages. Only numbers and known step ids: no model name, role
/// or other text from the files.
fn run_conditions(dir: &Path, run: &state::RunState) -> Vec<String> {
    let entries: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let now = crate::engine::now_millis();
    let samples = crate::host_load::read(dir);
    // A stopped run has no finish, so read its usage as for an open run: up to now.
    let mut open = run.clone();
    open.status = RunStatus::Open;
    let usage = crate::run_usage::summary(dir, &entries, &open, now);
    let known = state::step_ids(dir).unwrap_or_default();
    let mut lines = Vec::new();
    for stats in crate::timing::step_stats(&entries, now) {
        // Only a step of the run's table: the log is text, and a report prints no text from it.
        if !known.contains(&stats.step) {
            continue;
        }
        let mut parts = Vec::new();
        let start = samples.at(
            stats.rounds.first().and_then(|round| round.started_at),
            &stats.step,
        );
        if let Some(start) = start.and_then(crate::host_load::Sample::conditions) {
            if let Some(ratio) = start["loadPerCpu"].as_f64() {
                parts.push(format!("load per CPU {ratio:.1}"));
            }
            for (key, label) in [
                ("otherChecks", "other checks"),
                ("otherActive", "other active runs"),
            ] {
                if let Some(count) = start[key].as_u64() {
                    parts.push(format!("{label} {count}"));
                }
            }
        }
        let mut speed = [0u64; 3];
        for totals in usage["harness"]["byStep"][&stats.step]["byRole"]
            .as_object()
            .into_iter()
            .flat_map(|roles| roles.values())
        {
            for (sum, key) in speed.iter_mut().zip(["messages", "tokens", "ms"]) {
                *sum = sum.saturating_add(totals["speed"][key].as_u64().unwrap_or(0));
            }
        }
        if let [messages, tokens, ms] = speed
            && messages > 0
        {
            parts.push(format!(
                "speed {messages} messages, {tokens} tokens in {ms} ms"
            ));
        }
        if !parts.is_empty() {
            lines.push(format!("{}: {}", stats.step, parts.join(", ")));
        }
    }
    lines
}

fn harness(hide: &Hide) -> String {
    let present = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let name = if present("OPENCHAMBER_RUNTIME") {
        "OpenChamber"
    } else if present("OPENCODE") {
        "OpenCode"
    } else {
        return "unknown".into();
    };
    let version = opencode_version().map(|version| hide.field(&version, FIELD_LIMIT));
    match version.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(version) => format!("{name} (opencode {version})"),
        None => format!("{name} (version unknown)"),
    }
}

fn opencode_version() -> Option<String> {
    let deadline = adlc_base::clock::now() + Duration::from_secs(5);
    let mut command = Command::new("opencode");
    for name in SECRET_ENV {
        command.env_remove(name);
    }
    let mut child = command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take().expect("piped stdout");
    let (send, receive) = std::sync::mpsc::channel();
    // Drain stdout while polling the child. A descendant holding the pipe open
    // must not keep the report waiting past the deadline.
    let reader = std::thread::Builder::new().spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        // Reject an oversized line instead of passing a clipped secret to the scrubber.
        let max_bytes = FIELD_LIMIT * 4;
        let version = (&mut reader)
            .take((max_bytes + 1) as u64)
            .read_until(b'\n', &mut line)
            .ok()
            .filter(|&len| len <= max_bytes)
            .and_then(|_| String::from_utf8(line).ok());
        let _ = send.send(version);
        let _ = io::copy(&mut reader, &mut io::sink());
    });
    if reader.is_ok() {
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    return loop {
                        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
                        if remaining.is_zero() {
                            break None;
                        }
                        match receive.recv_timeout(adlc_base::clock::poll_slice(remaining)) {
                            Ok(version) => break version,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break None,
                        }
                    };
                }
                Ok(Some(_)) => return None,
                Ok(None) if adlc_base::clock::now() < deadline => {
                    let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
                    std::thread::sleep(adlc_base::clock::poll_slice(
                        Duration::from_millis(20).min(remaining),
                    ));
                }
                _ => break,
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}
