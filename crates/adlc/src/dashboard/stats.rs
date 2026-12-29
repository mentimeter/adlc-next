//! The Stats page: deterministic numbers from the committed run records and from v1 manifests
//! (contract §12, "The Stats page"). It writes nothing outside its local cache.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The version of the local cache format. Another version makes a full scan.
const CACHE_VERSION: u32 = 2;
/// The most records that one call reads from a repository.
const MAX_RECORDS: usize = 20_000;
/// The most bytes of one record that the call parses.
const MAX_RECORD_BYTES: usize = 4 << 20;
/// How long v1's baseline is, in days.
const V1_BASELINE_DAYS: u64 = 28;

#[derive(Serialize, Deserialize, Clone)]
struct CachedRun {
    run: String,
    at: u64,
    author: String,
    record: Value,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct V1Run {
    run: String,
    at: u64,
    author: String,
    finished: bool,
    mode: Option<String>,
    questions: u64,
    approvals: u64,
    /// Milliseconds by phase key (`P0` .. `P5`): agent, wait, rounds.
    phases: BTreeMap<String, [u64; 3]>,
    wall_ms: u64,
    wait_ms: u64,
    findings_verified: u64,
    findings_killed: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct RepoData {
    version: u32,
    /// The tips of every ref when the Next runs were read.
    fingerprint: String,
    /// The tree of `.adlc/manifest.d` when the v1 runs were parsed. v1 is retired, so its data
    /// stays cached while the Next refs move on.
    v1_fingerprint: String,
    next: Vec<CachedRun>,
    v1: Vec<V1Run>,
}

/// The step order that the step chart shows, from start to review.
const STEP_ORDER: &[&str] = &[
    "plan",
    "questions",
    "plan-approval",
    "premortem",
    "test-first",
    "base-proof",
    "build",
    "static-checks",
    "removal-check",
    "mutation",
    "advisory-check",
    "review",
    "second-opinion",
    "measure",
    "pull-request",
];

const PHASE_ORDER: &[&str] = &["P0", "P1", "P2", "P3", "P4", "P5", "P6"];

/// The newest committed record of each run in the clone whose main checkout is `top`.
fn read_runs(top: &Path) -> Vec<CachedRun> {
    let _ = adlc_evidence::fetch_record_refs(top);
    let Ok(listing) = crate::git::git_read(
        top,
        &[
            "--no-literal-pathspecs",
            "log",
            "--all",
            "--root",
            "--no-renames",
            "--no-ext-diff",
            "--diff-filter=AM",
            "--raw",
            "--no-abbrev",
            "--format=%x01%ct%x02%ae",
            "--",
            ":(glob).adlc/changes/*/run-record.json",
        ],
    ) else {
        return Vec::new();
    };
    let mut at = 0u64;
    let mut author = String::new();
    let mut seen = BTreeSet::new();
    let mut runs = Vec::new();
    for line in listing.lines() {
        if let Some(head) = line.strip_prefix('\u{1}') {
            let mut parts = head.split('\u{2}');
            at = parts
                .next()
                .and_then(|text| text.trim().parse::<u64>().ok())
                .map_or(0, |seconds| seconds.saturating_mul(1000));
            author = parts.next().unwrap_or_default().to_ascii_lowercase();
            continue;
        }
        let Some((fields, path)) = line.strip_prefix(':').and_then(|l| l.split_once('\t')) else {
            continue;
        };
        let blob = fields.split(' ').nth(3).unwrap_or_default();
        let parts: Vec<&str> = path.split('/').collect();
        let [".adlc", "changes", folder, "run-record.json"] = parts.as_slice() else {
            continue;
        };
        if !adlc_evidence::object_id(blob) || runs.len() >= MAX_RECORDS {
            continue;
        }
        let Ok(text) = crate::git::git_read(top, &["cat-file", "blob", blob]) else {
            continue;
        };
        if text.len() > MAX_RECORD_BYTES {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let run = record["run"].as_str().unwrap_or(folder).to_owned();
        if !seen.insert(run.clone()) {
            continue;
        }
        let trimmed = json!({
            "decisions": record["decisions"],
            "level": record["level"],
            "stats": record["stats"],
        });
        runs.push(CachedRun {
            run,
            at,
            author: author.clone(),
            record: trimmed,
        });
    }
    runs
}

fn phase_of(step: &str) -> Option<String> {
    adlc_signals::steps::phase(step).map(|n| format!("P{n}"))
}

fn v1_phase(phase: &str) -> Option<&'static str> {
    if phase.starts_with("P0") {
        Some("P0")
    } else if phase.starts_with("P1") {
        Some("P1")
    } else if phase.starts_with("P2") {
        Some("P2")
    } else if phase.starts_with("P3") {
        Some("P3")
    } else if phase.starts_with("P4") {
        Some("P4")
    } else if phase.starts_with("P5") || phase.starts_with("Post-P5") {
        Some("P5")
    } else {
        None
    }
}

/// The v1 runs of the repository: one per `.adlc/manifest.d/*.jsonl` file. Authors come from the
/// last commit that touched each file.
fn read_v1(top: &Path) -> Vec<V1Run> {
    let dir = top.join(".adlc/manifest.d");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let authors = v1_authors(top);
    let mut runs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let author = authors.get(name).cloned().unwrap_or_default();
        if let Some(run) = parse_v1(name, &text, author) {
            runs.push(run);
        }
    }
    runs
}

/// The author email of the last commit that touched each manifest file, one git call.
fn v1_authors(top: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(log) = crate::git::git_read(
        top,
        &[
            "log",
            "--format=%x01%ae",
            "--name-only",
            "--",
            ".adlc/manifest.d",
        ],
    ) else {
        return map;
    };
    let mut author = String::new();
    for line in log.lines() {
        if let Some(email) = line.strip_prefix('\u{1}') {
            author = email.trim().to_ascii_lowercase();
        } else if let Some(name) = line.strip_prefix(".adlc/manifest.d/") {
            map.entry(name.to_owned()).or_insert_with(|| author.clone());
        }
    }
    map
}

fn parse_ts_ms(ts: &str) -> Option<u64> {
    // "2026-12-18T11:33:11.916Z"
    let date = ts.get(0..10)?;
    let time = ts.get(11..19)?;
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    let mut tp = time.split(':');
    let hh: i64 = tp.next()?.parse().ok()?;
    let mm: i64 = tp.next()?.parse().ok()?;
    let ss: i64 = tp.next()?.parse().ok()?;
    let ms: i64 = ts.get(20..23).and_then(|f| f.parse().ok()).unwrap_or(0);
    let y0 = y - if m <= 2 { 1 } else { 0 };
    let era = if y0 >= 0 { y0 } else { y0 - 399 } / 400;
    let yoe = y0 - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let total = (((days * 24 + hh) * 60 + mm) * 60 + ss) * 1000 + ms;
    u64::try_from(total).ok()
}

fn parse_v1(name: &str, text: &str, author: String) -> Option<V1Run> {
    let mut run = V1Run {
        run: name.trim_end_matches(".jsonl").to_owned(),
        author,
        ..Default::default()
    };
    let mut first_at: Option<u64> = None;
    let mut latest_at = 0u64;
    let mut tickets = BTreeSet::new();
    for line in text.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let ts = event["ts"].as_str().and_then(parse_ts_ms);
        if let Some(ts) = ts {
            first_at = Some(first_at.map_or(ts, |a| a.min(ts)));
            latest_at = latest_at.max(ts);
        }
        if let Some(ticket) = event["ticket"].as_str() {
            tickets.insert(ticket.to_owned());
        }
        let gate = event["gate"]
            .as_str()
            .or_else(|| event["type"].as_str())
            .unwrap_or_default();
        let data = &event["data"];
        match gate {
            "spec-approval" => {
                run.approvals += 1;
                run.questions += data["questions"].as_u64().unwrap_or(0);
                if let Some(mode) = data["mode"].as_str() {
                    run.mode = Some(mode.to_owned());
                }
            }
            "ticket-complete" => run.finished = true,
            "phase-times" => {
                for row in data["rows"].as_array().into_iter().flatten() {
                    let Some(key) = row["phase"].as_str().and_then(v1_phase) else {
                        continue;
                    };
                    let entry = run.phases.entry(key.to_owned()).or_default();
                    let agent = (row["agentMin"].as_f64().unwrap_or(0.0) * 60_000.0) as u64;
                    let wait = (row["humanWaitMin"].as_f64().unwrap_or(0.0) * 60_000.0) as u64;
                    entry[0] = entry[0].saturating_add(agent);
                    entry[1] = entry[1].saturating_add(wait);
                    entry[2] = entry[2].saturating_add(row["rounds"].as_u64().unwrap_or(0));
                }
            }
            "p5-finding-verified" => run.findings_verified += 1,
            "p5-finding-killed" => run.findings_killed += 1,
            _ => {}
        }
    }
    if tickets.is_empty() && first_at.is_none() {
        return None;
    }
    run.at = latest_at;
    for entry in run.phases.values() {
        run.wall_ms = run
            .wall_ms
            .saturating_add(entry[0])
            .saturating_add(entry[1]);
        run.wait_ms = run.wait_ms.saturating_add(entry[1]);
    }
    Some(run)
}

/// The current tips of every ref, for the cache fingerprint.
fn fingerprint(top: &Path) -> String {
    let refs = crate::git::git_read(top, &["for-each-ref", "--format=%(refname) %(objectname)"])
        .unwrap_or_default();
    adlc_evidence::sha256(refs.as_bytes())
}

/// The tree of `.adlc/manifest.d` at HEAD, for the v1 cache.
fn v1_fingerprint(top: &Path) -> String {
    crate::git::git_read(
        top,
        &["rev-parse", "--verify", "-q", "HEAD:.adlc/manifest.d"],
    )
    .map(|out| out.trim().to_owned())
    .unwrap_or_default()
}

/// One repository's data, from the local cache when its refs did not change. v1's parsed
/// manifests are reused whenever `.adlc/manifest.d` is unchanged, even when Next refs move.
fn repo_data(top: &Path, common: &Path) -> RepoData {
    let stamp = fingerprint(top);
    let v1_stamp = v1_fingerprint(top);
    let cache_file = super::repos::state_folder().map(|folder| {
        folder.join("stats").join(format!(
            "{}.json",
            &adlc_evidence::sha256(common.to_string_lossy().as_bytes())[..24]
        ))
    });
    let cached = cache_file
        .as_ref()
        .and_then(|file| std::fs::read_to_string(file).ok())
        .and_then(|text| serde_json::from_str::<RepoData>(&text).ok())
        .filter(|data| data.version == CACHE_VERSION);
    if let Some(data) = &cached
        && data.fingerprint == stamp
    {
        return RepoData {
            version: data.version,
            fingerprint: data.fingerprint.clone(),
            v1_fingerprint: data.v1_fingerprint.clone(),
            next: data.next.clone(),
            v1: data.v1.clone(),
        };
    }
    let v1 = match &cached {
        Some(data) if data.v1_fingerprint == v1_stamp => data.v1.clone(),
        _ => read_v1(top),
    };
    let data = RepoData {
        version: CACHE_VERSION,
        fingerprint: stamp,
        v1_fingerprint: v1_stamp,
        next: read_runs(top),
        v1,
    };
    if let Some(file) = &cache_file
        && let Some(parent) = file.parent()
        && std::fs::create_dir_all(parent).is_ok()
    {
        let _ = std::fs::write(file, serde_json::to_string(&data).unwrap_or_default());
    }
    data
}

fn median(mut values: Vec<u64>) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let middle = values.len() / 2;
    Some(if values.len().is_multiple_of(2) {
        values[middle - 1].saturating_add(values[middle]) / 2
    } else {
        values[middle]
    })
}

fn percent(part: u64, whole: u64) -> Option<u64> {
    (whole > 0).then(|| part.saturating_mul(100) / whole)
}

/// The Next numbers for runs whose record is in `[from, to)`.
fn next_stats(runs: &[&CachedRun], from: u64, to: u64) -> Value {
    let mut timed = 0usize;
    let mut walls = Vec::new();
    let mut waits = Vec::new();
    let mut stopped = 0usize;
    let mut grew = 0usize;
    let mut sizes: BTreeMap<String, usize> = BTreeMap::new();
    struct Step {
        walls: Vec<u64>,
        cores: Vec<u64>,
        waits: Vec<u64>,
        refusals: u64,
        reasons: BTreeMap<String, u64>,
        runs: usize,
        rounds: u64,
    }
    let mut steps: BTreeMap<String, Step> = BTreeMap::new();
    let mut phases: BTreeMap<String, [u64; 3]> = BTreeMap::new();
    let mut by_owner = 0u64;
    let mut by_other = 0u64;
    let mut questions = 0u64;
    let mut approvals = 0u64;
    let mut answer_ms: Vec<u64> = Vec::new();
    let selected: Vec<&CachedRun> = runs
        .iter()
        .filter(|run| run.at >= from && run.at < to)
        .copied()
        .collect();
    for run in &selected {
        let record = &run.record;
        let decisions = record["decisions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if decisions.iter().any(|d| d["kind"] == "stop") {
            stopped += 1;
        }
        for decision in decisions {
            let kind = decision["kind"].as_str().unwrap_or_default();
            if kind == "planning" {
                questions += 1;
            } else if kind == "approval" {
                approvals += 1;
            } else {
                continue;
            }
            if decision["source"] == "owner" {
                by_owner += 1;
                if let (Some(asked), Some(answered)) = (
                    decision["askedAt"].as_u64(),
                    decision["answeredAt"].as_u64(),
                ) {
                    answer_ms.push(answered.saturating_sub(asked));
                }
            } else if decision["source"].is_string() {
                by_other += 1;
            }
        }
        let level = &record["level"];
        let start = level["start"].as_str();
        if let Some(size) = start {
            *sizes.entry(size.to_owned()).or_default() += 1;
            if level["final"]
                .as_str()
                .is_some_and(|end| Some(end) != start)
            {
                grew += 1;
            }
        }
        let section = &record["stats"];
        let list = section["steps"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if list.is_empty() {
            continue;
        }
        timed += 1;
        let mut total_wall = 0u64;
        let mut total_wait = 0u64;
        for step in list {
            let name = step["step"].as_str().unwrap_or("unknown");
            let wait = crate::run_stats::read::owner_wait(step).unwrap_or(0);
            let core = crate::run_stats::read::adlc_ms(step).unwrap_or(0);
            let wall = step["wallMs"].as_u64().unwrap_or(0);
            total_wall = total_wall.saturating_add(wall);
            total_wait = total_wait.saturating_add(wait);
            if let Some(key) = phase_of(name) {
                let entry = phases.entry(key).or_default();
                entry[0] = entry[0].saturating_add(wall.saturating_sub(core).saturating_sub(wait));
                entry[1] = entry[1].saturating_add(wait);
                entry[2] = entry[2].saturating_add(core);
            }
            let entry = steps.entry(name.to_owned()).or_insert_with(|| Step {
                walls: Vec::new(),
                cores: Vec::new(),
                waits: Vec::new(),
                refusals: 0,
                reasons: BTreeMap::new(),
                runs: 0,
                rounds: 0,
            });
            entry.runs += 1;
            entry.walls.push(wall);
            entry.cores.push(core);
            entry.waits.push(wait);
            entry.rounds += crate::run_stats::read::rounds(step);
            for (reason, count) in step["refusals"].as_object().into_iter().flatten() {
                let count = count.as_u64().unwrap_or(0);
                entry.refusals += count;
                *entry.reasons.entry(reason.clone()).or_default() += count;
            }
        }
        if total_wall > 0 {
            walls.push(total_wall);
            waits.push(total_wait);
        }
    }
    let order = |name: &str| {
        STEP_ORDER
            .iter()
            .position(|step| *step == name)
            .unwrap_or(STEP_ORDER.len())
    };
    let mut step_names: Vec<&String> = steps.keys().collect();
    step_names.sort_by(|a, b| order(a).cmp(&order(b)).then_with(|| a.cmp(b)));
    let step_rows: Vec<Value> = step_names
        .iter()
        .map(|name| {
            let step = &steps[*name];
            let wall = median(step.walls.clone()).unwrap_or(0);
            let core = median(step.cores.clone()).unwrap_or(0);
            let wait = median(step.waits.clone()).unwrap_or(0);
            let agent = wall.saturating_sub(core).saturating_sub(wait);
            let mut reasons: Vec<(&String, &u64)> = step.reasons.iter().collect();
            reasons.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
            json!({
                "step": name,
                "phase": phase_of(name),
                "runs": step.runs,
                "wallMs": wall,
                "agentMs": agent,
                "adlcMs": core,
                "waitMs": wait,
                "refusals": step.refusals,
                "rounds": step.rounds,
                "reasons": reasons.iter().take(3).map(|(reason, count)| json!({"reason": reason, "count": count})).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut struggles: Vec<Value> = step_rows
        .iter()
        .filter(|row| row["refusals"].as_u64().unwrap_or(0) > 0)
        .cloned()
        .collect();
    struggles.sort_by(|a, b| {
        b["refusals"]
            .as_u64()
            .cmp(&a["refusals"].as_u64())
            .then_with(|| a["step"].as_str().cmp(&b["step"].as_str()))
    });
    let phase_rows: Vec<Value> = PHASE_ORDER
        .iter()
        .filter_map(|key| {
            let times = phases.get(*key)?;
            let name = adlc_signals::steps::phase_name(key[1..].parse().ok()?)
                .unwrap_or_default()
                .to_owned();
            Some(json!({
                "key": key,
                "name": name,
                "agentMs": times[0],
                "waitMs": times[1],
                "adlcMs": times[2],
                "wallMs": times[0] + times[1] + times[2],
            }))
        })
        .collect();
    let total = selected.len() as u64;
    let stopped_total = stopped as u64;
    json!({
        "runs": total,
        "finished": total.saturating_sub(stopped_total),
        "timed": timed,
        "stopped": stopped_total,
        "grew": grew,
        "medianWallMs": median(walls),
        "medianWaitMs": median(waits),
        "sizes": sizes,
        "steps": step_rows,
        "phases": phase_rows,
        "struggles": struggles,
        "decisions": {
            "questions": questions,
            "approvals": approvals,
            "owner": by_owner,
            "other": by_other,
            "medianAnswerMs": median(answer_ms),
        },
        "finishedShare": percent(total.saturating_sub(stopped_total), total),
    })
}

/// v1's numbers for the given window and threshold.
fn v1_stats(runs: &[&V1Run], from: u64, to: u64) -> Value {
    let selected: Vec<&&V1Run> = runs
        .iter()
        .filter(|run| run.at >= from && run.at < to)
        .collect();
    let total = selected.len() as u64;
    let finished: u64 = selected.iter().filter(|r| r.finished).count() as u64;
    let walls: Vec<u64> = selected
        .iter()
        .filter(|r| r.wall_ms > 0)
        .map(|r| r.wall_ms)
        .collect();
    let waits: Vec<u64> = selected
        .iter()
        .filter(|r| r.wall_ms > 0)
        .map(|r| r.wait_ms)
        .collect();
    let mut phases: BTreeMap<String, [u64; 4]> = BTreeMap::new();
    let mut questions = 0u64;
    let mut approvals = 0u64;
    for run in &selected {
        questions += run.questions;
        approvals += run.approvals;
        for (key, times) in &run.phases {
            let entry = phases.entry(key.clone()).or_default();
            entry[0] += times[0];
            entry[1] += times[1];
            entry[2] += times[2];
            entry[3] += 1;
        }
    }
    let phase_rows: Vec<Value> = PHASE_ORDER
        .iter()
        .filter_map(|key| {
            let times = phases.get(*key)?;
            let name = adlc_signals::steps::phase_name(key[1..].parse().ok()?)
                .unwrap_or_default()
                .to_owned();
            let count = times[3].max(1);
            Some(json!({
                "key": key,
                "name": name,
                "agentMs": times[0] / count,
                "waitMs": times[1] / count,
                "adlcMs": 0,
                "wallMs": (times[0] + times[1]) / count,
                "runs": times[3],
            }))
        })
        .collect();
    json!({
        "runs": total,
        "finished": finished,
        "finishedShare": percent(finished, total),
        "timed": walls.len(),
        "medianWallMs": median(walls),
        "medianWaitMs": median(waits),
        "phases": phase_rows,
        "decisions": {
            "questions": questions,
            "approvals": approvals,
            "owner": Value::Null,
            "other": Value::Null,
            "medianAnswerMs": Value::Null,
        },
    })
}

/// The Stats reply for the selected repositories. `v1` is v1's baseline: the 28 days that end
/// at v1's latest run in the selected repositories. When `outside_clone` is true, each
/// repository's git reads use its checkout as the trusted-program working folder.
pub fn compute(
    repos: &[(String, PathBuf)],
    days: u64,
    me: bool,
    emails: &BTreeMap<String, String>,
    now_ms: u64,
    outside_clone: bool,
) -> Value {
    let days = if days == 30 { 30 } else { 7 };
    let cutoff = now_ms.saturating_sub(days * 24 * 60 * 60 * 1000);
    let today = now_ms.saturating_add(24 * 60 * 60 * 1000);
    let mut next_all: Vec<(CachedRun, bool)> = Vec::new();
    let mut v1_all: Vec<(V1Run, bool)> = Vec::new();
    // v1's baseline ends at the latest v1 run in the repository that used v1 most, whatever
    // the author filter: the day v1 stopped being the default there.
    let mut latest_v1_all = 0u64;
    let mut latest_v1_me = 0u64;
    let mut v1_main_count = 0usize;
    for (name, top) in repos {
        let common = top.join(".git");
        let data =
            super::web::with_repository_lookup(outside_clone, top, || repo_data(top, &common));
        let email = emails.get(name.as_str()).map(String::as_str);
        for run in data.next {
            let mine = email.is_some_and(|email| run.author == *email);
            if !me || mine {
                next_all.push((run, true));
            }
        }
        let repo_count = data.v1.len();
        let mut repo_latest = 0u64;
        for run in data.v1 {
            repo_latest = repo_latest.max(run.at);
            let mine = email.is_some_and(|email| run.author == *email);
            if !me || mine {
                latest_v1_me = latest_v1_me.max(run.at);
                v1_all.push((run, true));
            }
        }
        if repo_count > v1_main_count {
            v1_main_count = repo_count;
            latest_v1_all = repo_latest;
        }
    }
    let next_refs: Vec<&CachedRun> = next_all.iter().map(|(run, _)| run).collect();
    let next = next_stats(&next_refs, cutoff, today);
    // v1's baseline: the 28 days that end at v1's latest run in these repositories.
    let v1_refs: Vec<&V1Run> = v1_all.iter().map(|(run, _)| run).collect();
    // Under Me, the baseline ends at the person's own latest v1 run, so their v1 usage shows.
    let latest_v1 = if me { latest_v1_me } else { latest_v1_all }.min(now_ms);
    let end = if latest_v1 == 0 {
        0
    } else {
        latest_v1.saturating_add(1)
    };
    let start = end.saturating_sub(V1_BASELINE_DAYS * 24 * 60 * 60 * 1000);
    let v1_baseline = if latest_v1 == 0 {
        v1_stats(&v1_refs, 0, 0)
    } else {
        v1_stats(&v1_refs, start, end)
    };
    let v1_from = if latest_v1 == 0 {
        Value::Null
    } else {
        json!(start)
    };
    let v1_to = if latest_v1 == 0 {
        Value::Null
    } else {
        json!(end)
    };
    json!({
        "ok": true,
        "days": days,
        "computedAt": now_ms,
        "next": next,
        "v1": v1_baseline,
        "v1From": v1_from,
        "v1To": v1_to,
        "baselineDays": V1_BASELINE_DAYS,
    })
}
