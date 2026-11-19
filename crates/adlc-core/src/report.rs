//! A read-only diagnostic bundle for a tester report.

use crate::{
    git,
    ids::is_ticket_id,
    state::{self, RunState, RunStatus, WaitingFor},
};
use serde_json::Value;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const FIELD_LIMIT: usize = 2_000;
const EVENT_LIMIT: usize = 5;
const SECRET_ENV: [&str; 3] = ["GH_TOKEN", "GITHUB_TOKEN", "AI_GATEWAY_API_KEY"];

pub(crate) fn bundle(cwd: &Path, run_id: Option<&str>) -> Result<String, String> {
    let known: Vec<_> = SECRET_ENV
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter(|value| !value.is_empty())
        .collect();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    render(cwd, run_id)
        .map(|text| adlc_evidence::scrub(&text, &known))
        .map_err(|error| adlc_evidence::scrub(&error, &known))
}

fn render(cwd: &Path, run_id: Option<&str>) -> Result<String, String> {
    let repo = git::discover(cwd).ok();
    let branch = repo.as_ref().and_then(|repo| repo.branch.as_deref());
    let run = match run_id {
        Some(id) => {
            let run = repo
                .as_ref()
                .filter(|_| is_ticket_id(id))
                .and_then(|repo| state::load(&repo.common_dir, id).ok())
                .filter(|run| run.run == id);
            Some(run.ok_or_else(|| {
                let id = field(id, FIELD_LIMIT);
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
        harness()
    );
    let branch = run
        .as_ref()
        .and_then(|run| run.branch.as_deref())
        .or(branch)
        .unwrap_or("none");
    let branch = field(branch, FIELD_LIMIT);
    if let Some((repo, run)) = repo.as_ref().zip(run.as_ref()) {
        let dir = state::run_dir(&repo.common_dir, &run.run);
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
        let step = field(&step, FIELD_LIMIT);
        let title = title(&repo.top, run);
        let (refusal, events) = read_log(&dir);
        let refusal = refusal.or_else(|| {
            let counted = run.counted_refusal.as_ref()?;
            Some([
                "unknown".into(),
                field(&counted.message, FIELD_LIMIT),
                field(&counted.next, FIELD_LIMIT),
            ])
        });
        writeln!(
            text,
            "run: {}\nbranch: {branch}\nstep: {step}\nstatus: {status}\nwaiting for: {waiting}\ntitle: {title}",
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
        writeln!(text, "log (last {EVENT_LIMIT} events):").unwrap();
        for event in events {
            writeln!(text, "  {event}").unwrap();
        }
    } else {
        writeln!(
            text,
            "run: none\nbranch: {branch}\nstep: unknown\ntitle: none\nlast refusal: none\nlog (last {EVENT_LIMIT} events):"
        )
        .unwrap();
    }
    Ok(text)
}

fn field(text: &str, limit: usize) -> String {
    text.chars()
        .take(limit)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn title(top: &Path, run: &RunState) -> String {
    let ticket = top.join(".adlc/changes").join(&run.run).join("ticket.json");
    let ticket = fs::read(ticket)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    if let Some(title) = ticket.as_ref().and_then(|ticket| ticket["title"].as_str())
        && !title.trim().is_empty()
    {
        return field(title, FIELD_LIMIT);
    }
    field(
        run.request
            .lines()
            .next()
            .filter(|line| !line.trim().is_empty())
            .unwrap_or("none"),
        120,
    )
}

fn read_log(dir: &Path) -> (Option<[String; 3]>, VecDeque<String>) {
    let mut last_refusal = None;
    let mut events = VecDeque::with_capacity(EVENT_LIMIT);
    let Ok(log) = File::open(dir.join("log.jsonl")) else {
        return (last_refusal, events);
    };
    for entry in BufReader::new(log)
        .split(b'\n')
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_slice::<Value>(&line).ok())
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
            last_refusal = Some([code, message, next].map(|value| field(value, FIELD_LIMIT)));
        }
        let Some(op) = entry["request"]["op"].as_str() else {
            continue;
        };
        let ts = match &entry["ts"] {
            Value::Number(ts) => ts.to_string(),
            Value::String(ts) => field(ts, FIELD_LIMIT),
            _ => continue,
        };
        let step = reply["step"]
            .as_str()
            .or_else(|| entry["request"]["step"].as_str());
        let result = if ok { "ok" } else { "refused" };
        let code = (!ok).then(|| refusal["code"].as_str()).flatten();
        let mut event = format!("{ts} {}", field(op, FIELD_LIMIT));
        for part in step.into_iter().chain([result]).chain(code) {
            write!(event, " {}", field(part, FIELD_LIMIT)).unwrap();
        }
        if events.len() == EVENT_LIMIT {
            events.pop_front();
        }
        events.push_back(event);
    }
    (last_refusal, events)
}

fn harness() -> String {
    let present = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let name = if present("OPENCHAMBER_RUNTIME") {
        "OpenChamber"
    } else if present("OPENCODE") {
        "OpenCode"
    } else {
        return "unknown".into();
    };
    match opencode_version() {
        Some(version) => format!("{name} (opencode {version})"),
        None => format!("{name} (version unknown)"),
    }
}

fn opencode_version() -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(5);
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
        let version = (&mut reader)
            .take((FIELD_LIMIT * 4) as u64)
            .read_until(b'\n', &mut line)
            .ok()
            .and_then(|_| std::str::from_utf8(&line).ok())
            .map(|line| field(line.trim(), FIELD_LIMIT))
            .filter(|line| !line.is_empty());
        let _ = send.send(version);
        let _ = io::copy(&mut reader, &mut io::sink());
    });
    if reader.is_ok() {
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    return receive
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .ok()
                        .flatten();
                }
                Ok(Some(_)) => return None,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => break,
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}
