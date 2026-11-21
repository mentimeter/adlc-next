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

/// Validate the whole report before appending any records.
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
    if messages.len() > MAX_MESSAGES || !messages.iter().all(valid_raw) {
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
    let records = usage::normalize(request, now_millis()).map_err(|_| bad_report())?;
    usage::append(&run_dir.join("usage.jsonl"), &records).map_err(|e| {
        Refusal::new(
            "usage-io",
            format!("Could not append usage evidence: {e}."),
            "Make the run folder writable and retry the report.",
        )
    })?;
    Ok(json!({"ok":true}))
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
        );
    }
    let started = entries
        .iter()
        .find(|e| e["request"]["op"] == "start" && e["reply"]["ok"] == true)
        .and_then(|e| e["ts"].as_u64());
    let Some(started) = started else {
        return Value::Null;
    };
    let finished = entries
        .iter()
        .find(|e| {
            let op = e["request"]["op"].as_str().unwrap_or("");
            let r = &e["reply"];
            r["ok"] == true
                && (op == "stop" && r["status"] == "stopped"
                    || matches!(op, "start" | "next" | "done" | "answer" | "turn-ended")
                        && (r["finished"] == true
                            || r["status"] == "finished"
                            || r.get("step") == Some(&Value::Null)
                                && r["position"]
                                    .as_array()
                                    .is_some_and(|p| p.len() == 2 && p[0] == p[1])))
        })
        .and_then(|e| e["ts"].as_u64());
    if state.status != RunStatus::Open && finished.is_none() {
        return Value::Null;
    }
    let Some(anchors) = timing::windows(entries, finished.unwrap_or(now)) else {
        return Value::Null;
    };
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
    let mut unique = BTreeSet::new();
    for entry in entries {
        let reply = &entry["reply"];
        if reply["ok"] != true
            || !matches!(
                entry["request"]["op"].as_str(),
                Some("start" | "next" | "done" | "answer" | "turn-ended")
            )
        {
            continue;
        }
        if let (Some(step), Some(brief), Some(role)) = (
            reply["step"].as_str(),
            reply["dispatch"]["brief"].as_str(),
            reply["dispatch"]["role"].as_str(),
        ) {
            let model = reply["dispatch"]["model"].as_str().unwrap_or_default();
            unique.insert((
                step.to_owned(),
                format!("{:x}", Sha256::digest(brief.as_bytes())),
                role.to_owned(),
                model.to_owned(),
            ));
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
        usage::summarize_with_parents(log.as_ref(), &windows, &attribution, now, |session| {
            run_dir
                .ancestors()
                .nth(3)
                .and_then(|common| crate::state::parent_of(common, session))
        }),
    )
}
