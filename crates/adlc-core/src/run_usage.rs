//! Append and summarize harness usage without reading the harness session store.
use crate::{
    engine::now_millis,
    refusal::Refusal,
    state::{RunState, RunStatus},
    timing,
};
use adlc_models::{
    spend,
    usage::{self, Attribution, IssuedBrief, StepWindow},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};

const MAX_MESSAGES: usize = 10_000;
const MAX_FIELD: usize = 4096;
const MAX_REPORT: usize = 4 * 1024 * 1024;
const MAX_FILE: u64 = 16 * 1024 * 1024;
const FULL_MARKER: &str = "usage-file-full";

fn bad_report() -> Refusal {
    Refusal::new(
        "bad-usage",
        "The usage report is malformed or too large.",
        "Send a valid usage report with bounded fields and at most 10000 messages, then retry.",
    )
}

fn bounded(value: &Value, depth: usize) -> bool {
    if depth > 12 {
        return false;
    }
    match value {
        Value::String(s) => s.len() <= MAX_FIELD,
        Value::Array(a) => a.len() <= MAX_MESSAGES && a.iter().all(|v| bounded(v, depth + 1)),
        Value::Object(o) => {
            o.len() <= 128
                && o.iter()
                    .all(|(k, v)| k.len() <= MAX_FIELD && bounded(v, depth + 1))
        }
        _ => true,
    }
}

fn valid_raw(message: &Value) -> bool {
    if !message.is_object() || !message["time"].is_object() {
        return false;
    }
    if !message["tokens"].is_null() && !message["tokens"].is_object() {
        return false;
    }
    if !message["tokens"]["cache"].is_null() && !message["tokens"]["cache"].is_object() {
        return false;
    }
    let created = message["time"]["created"].as_u64();
    let completed = message["time"]["completed"].as_u64();
    !matches!((created, completed), (Some(a), Some(b)) if b < a)
}

/// Validate the report and append valid messages; malformed messages are skipped.
pub fn record(run_dir: &Path, request: &Value) -> Result<Value, Refusal> {
    let required = [
        "session",
        "parentSession",
        "source",
        "semantics",
        "dispatch",
        "messages",
    ];
    if !request.is_object()
        || request["op"] != "usage"
        || request["source"] != "opencode"
        || request["semantics"] != "opencode-v2"
        || request["session"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
        || request["parentSession"]
            .as_str()
            .is_some_and(|s| s.trim().is_empty())
        || required.iter().any(|k| request.get(k).is_none())
        || !bounded(request, 0)
        || serde_json::to_vec(request).map_or(true, |v| v.len() > MAX_REPORT)
    {
        return Err(bad_report());
    }
    let messages = request["messages"].as_array().ok_or_else(bad_report)?;
    if messages.len() > MAX_MESSAGES {
        return Err(bad_report());
    }
    let dispatch = &request["dispatch"];
    if !dispatch.is_null() {
        if !dispatch.is_object()
            || ["call", "agent", "model", "briefSha256"]
                .iter()
                .any(|k| dispatch.get(k).is_none())
        {
            return Err(bad_report());
        }
        if let Some(hash) = dispatch["briefSha256"].as_str()
            && (hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
        {
            return Err(bad_report());
        }
    }
    let now = now_millis();
    let mut base = request.clone();
    base["messages"] = json!([]);
    let mut records = usage::normalize(&base, now).map_err(|_| bad_report())?;
    base["dispatch"] = Value::Null;
    let mut skipped = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        base["messages"] = json!([message]);
        match valid_raw(message)
            .then(|| usage::normalize(&base, now))
            .transpose()
        {
            Ok(Some(mut valid)) => records.append(&mut valid),
            _ => skipped.push(json!({"index":index,"reason":"invalid-message"})),
        }
    }
    let finish = crate::state::read_log_tail(run_dir).ok().and_then(|log| {
        let entries: Vec<Value> = log
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        timing::finish_time(&entries)
    });
    if finish.is_some_and(|end| {
        records.iter().any(
            |r| matches!(r, usage::Record::Message(m) if m.created > end.saturating_add(600_000)),
        )
    }) {
        return Err(Refusal::new(
            "usage-too-late",
            "A message was created more than ten minutes after the run ended.",
            "Remove late messages and retry the report.",
        ));
    }
    let path = run_dir.join("usage.jsonl");
    let size = match std::fs::metadata(&path) {
        Ok(metadata) => metadata.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => {
            return Err(Refusal::new(
                "usage-io",
                format!("Could not inspect usage evidence: {e}."),
                "Restore access to the run folder and retry.",
            ));
        }
    };
    let added: u64 = records
        .iter()
        .map(|r| r.to_json().to_string().len() as u64 + 1)
        .sum();
    if size.saturating_add(added) > MAX_FILE || run_dir.join(FULL_MARKER).exists() {
        std::fs::write(run_dir.join(FULL_MARKER), b"full\n").map_err(|e| {
            Refusal::new(
                "usage-io",
                format!("Could not mark the usage file full: {e}."),
                "Make the run folder writable and retry.",
            )
        })?;
        return Err(Refusal::new(
            "usage-file-full",
            "The run usage file is full.",
            "Keep the recorded usage and stop reporting to this run.",
        ));
    }
    usage::append(&path, &records).map_err(|e| {
        Refusal::new(
            "usage-io",
            format!("Could not append usage evidence: {e}."),
            "Make the run folder writable and retry the report.",
        )
    })?;
    Ok(json!({"ok":true,"skipped":skipped.len(),"skipReasons":skipped}))
}

fn mark_full(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map.contains_key("complete") {
                map.insert("complete".into(), json!(false));
            }
            for child in map.values_mut() {
                mark_full(child);
            }
        }
        Value::Array(array) => {
            for child in array {
                mark_full(child);
            }
        }
        _ => {}
    }
}

fn with_full_marker(run_dir: &Path, mut harness: Value) -> Value {
    if run_dir.join(FULL_MARKER).exists() {
        mark_full(&mut harness);
        harness["complete"] = json!(false);
        harness["reason"] = json!("usage-file-full");
    }
    harness
}

/// Compute a read-only usage summary from the persisted run facts.
pub fn summary(run_dir: &Path, entries: &[Value], state: &RunState, now: u64) -> Value {
    let log = match usage::read(&run_dir.join("usage.jsonl")) {
        Ok(log) => log,
        Err(_) => return Value::Null,
    };
    let core = match spend::summary(&run_dir.join("spend.jsonl")) {
        Ok(core) => core,
        Err(_) => return Value::Null,
    };
    if log.is_none() {
        return usage::combine_spend(
            &core,
            with_full_marker(
                run_dir,
                usage::summarize(
                    None,
                    &[],
                    &Attribution {
                        holders: &[],
                        started: 0,
                        finished: None,
                        briefs: &[],
                    },
                    now,
                ),
            ),
        );
    }
    let started = entries
        .iter()
        .find(|e| e["request"]["op"] == "start" && e["reply"]["ok"] == true)
        .and_then(|e| e["ts"].as_u64());
    let Some(started) = started else {
        return Value::Null;
    };
    let Some((anchors, finished)) = timing::windows(entries, now) else {
        return Value::Null;
    };
    if state.status != RunStatus::Open && finished.is_none() {
        return Value::Null;
    }
    let windows: Vec<_> = anchors
        .iter()
        .map(|(step, since, until)| StepWindow {
            step,
            since: *since,
            until: Some(*until),
        })
        .collect();
    let mut holders = state.sessions.clone();
    holders.insert(state.session.clone());
    for entry in entries.iter().filter(|e| e["event"] == "session-adopted") {
        for field in ["from", "to"] {
            if let Some(s) = entry[field].as_str() {
                holders.insert(s.to_owned());
            }
        }
    }
    let holder_refs: Vec<_> = holders.iter().map(String::as_str).collect();
    // Every brief that a reply names counts: the packet's `dispatch`, each entry of its
    // `dispatches`, such as parallel reviewers, and the dispatch of a refusal. A refusal names
    // no step, so its brief belongs to the step of the last packet.
    let mut unique = BTreeSet::new();
    let mut open_step: Option<String> = None;
    for entry in entries {
        let reply = &entry["reply"];
        if !matches!(
            entry["request"]["op"].as_str(),
            Some("start" | "next" | "done" | "answer" | "turn-ended")
        ) {
            continue;
        }
        if let Some(step) = reply["step"].as_str() {
            open_step = Some(step.to_owned());
        }
        let Some(step) = open_step.as_deref() else {
            continue;
        };
        let named = std::iter::once(&reply["dispatch"])
            .chain(reply["dispatches"].as_array().into_iter().flatten())
            .chain(std::iter::once(&reply["refusal"]["dispatch"]));
        for dispatch in named {
            if let (Some(brief), Some(role)) =
                (dispatch["brief"].as_str(), dispatch["role"].as_str())
            {
                let model = dispatch["model"].as_str().unwrap_or_default();
                unique.insert((
                    step.to_owned(),
                    adlc_evidence::lower_hex(&Sha256::digest(brief.as_bytes())),
                    role.to_owned(),
                    model.to_owned(),
                ));
            }
        }
    }
    let briefs: Vec<_> = unique
        .iter()
        .map(|(step, sha, role, model)| IssuedBrief {
            step,
            sha256: sha,
            role,
            model,
        })
        .collect();
    let attribution = Attribution {
        holders: &holder_refs,
        started,
        finished,
        briefs: &briefs,
    };
    usage::combine_spend(
        &core,
        with_full_marker(
            run_dir,
            usage::summarize_with_parents(log.as_ref(), &windows, &attribution, now, |session| {
                run_dir
                    .ancestors()
                    .nth(3)
                    .and_then(|common| crate::state::parent_of(common, session))
            }),
        ),
    )
}
