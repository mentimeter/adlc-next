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
    let (records, skipped) = prepare(run_dir, request, now_millis())?;
    commit(run_dir, &records)?;
    Ok(applied(skipped))
}

fn applied(skipped: Vec<Value>) -> Value {
    json!({"ok":true,"skipped":skipped.len(),"skipReasons":skipped})
}

/// The records of a report received at `now`, and the messages it skips. Writes nothing.
fn prepare(
    run_dir: &Path,
    request: &Value,
    now: u64,
) -> Result<(Vec<usage::Record>, Vec<Value>), Refusal> {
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
    Ok((records, skipped))
}

fn lines(records: &[usage::Record]) -> Vec<u8> {
    records
        .iter()
        .flat_map(|r| format!("{}\n", r.to_json()).into_bytes())
        .collect()
}

/// Append the records to `usage.jsonl`, within its size cap.
fn commit(run_dir: &Path, records: &[usage::Record]) -> Result<(), Refusal> {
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
    usage::append(&path, records).map_err(|e| {
        Refusal::new(
            "usage-io",
            format!("Could not append usage evidence: {e}."),
            "Make the run folder writable and retry the report.",
        )
    })
}

/// Reports wait in this folder of the run while the run lock is busy.
const INBOX: &str = "usage-inbox";
/// The report that a drain is applying, with the size of `usage.jsonl` before it.
const APPLYING: &str = "applying.json";
const INBOX_VERSION: u64 = 1;
/// The most files the inbox holds. Its bytes are capped as the usage file is.
const MAX_INBOX_ENTRIES: usize = 1000;
/// A saved report that refuses this way refuses the same way on every try, so it ends.
const FINAL: [&str; 3] = ["bad-usage", "usage-too-late", "usage-file-full"];

/// A report that waits in the inbox, with the facts ADLC resolved when it arrived.
struct Saved {
    id: String,
    session: String,
    parent: Option<String>,
    /// The dispatch offer of the run when the report arrived.
    offer: Option<u64>,
    received: u64,
    request: Value,
}

fn inbox_io(path: &Path, error: &std::io::Error) -> Refusal {
    Refusal::new(
        "usage-inbox",
        format!(
            "Could not apply the saved usage reports at {}: {error}.",
            path.display()
        ),
        "Make the run folder readable and writable, then retry.",
    )
}

fn malformed(path: &Path) -> Refusal {
    Refusal::new(
        "usage-inbox",
        format!(
            "The saved usage report {} is malformed or comes from another version of adlc-next, so its outcome is unknown.",
            path.display()
        ),
        "If a newer adlc-next saved it, update adlc-next and retry. Otherwise move the file out of the run folder, which drops that report, then retry.",
    )
}

fn report_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = adlc_base::clock::system_now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!(
        "{nanos:020}-{:010}-{:010}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// Validate a report and save it in the run's inbox for a later [`drain`]. Returns its id.
/// The caller resolved the run, the session's parent and the dispatch offer at `received`.
pub(crate) fn enqueue(
    run_dir: &Path,
    run: &str,
    session: &str,
    parent: Option<&str>,
    offer: Option<u64>,
    received: u64,
    request: &Value,
) -> Result<String, Refusal> {
    prepare(run_dir, request, received)?;
    let inbox = run_dir.join(INBOX);
    let io = |e: std::io::Error| {
        Refusal::new(
            "usage-io",
            format!(
                "Could not save the usage report in {}: {e}.",
                inbox.display()
            ),
            "Make the run folder writable and retry the report.",
        )
    };
    let id = report_id();
    let entry = json!({
        "version": INBOX_VERSION, "id": id, "run": run, "session": session,
        "parentSession": parent, "dispatchOffer": offer, "receivedAt": received, "request": request,
    })
    .to_string();
    // Only the inbox itself is made: a run folder that is gone is not made again.
    match std::fs::create_dir(&inbox) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(io(e)),
        _ => {}
    }
    let (mut count, mut bytes) = (0usize, entry.len() as u64);
    for saved in std::fs::read_dir(&inbox).map_err(io)? {
        let saved = saved.map_err(io)?;
        count += 1;
        bytes = bytes.saturating_add(saved.metadata().map_err(io)?.len());
    }
    // A harness that reports without end while the lock stays busy cannot fill the disk. A
    // report that is not kept makes the harness usage incomplete, as a full usage file does.
    if count >= MAX_INBOX_ENTRIES || bytes > MAX_FILE || run_dir.join(FULL_MARKER).exists() {
        std::fs::write(run_dir.join(FULL_MARKER), b"full\n").map_err(io)?;
        return Err(Refusal::new(
            "usage-file-full",
            "The run usage file is full.",
            "Keep the recorded usage and stop reporting to this run.",
        ));
    }
    adlc_evidence::write_atomic(&inbox.join(format!("{id}.json")), entry.as_bytes()).map_err(io)?;
    Ok(id)
}

fn read_saved(path: &Path, run: &str) -> Result<Saved, Refusal> {
    let bytes = std::fs::read(path).map_err(|e| inbox_io(path, &e))?;
    let entry: Value = serde_json::from_slice(&bytes).map_err(|_| malformed(path))?;
    let text = |value: &Value| {
        value
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    };
    let parent = match &entry["parentSession"] {
        Value::Null => None,
        value => Some(text(value).ok_or_else(|| malformed(path))?),
    };
    let offer = match &entry["dispatchOffer"] {
        Value::Null => None,
        value => Some(value.as_u64().ok_or_else(|| malformed(path))?),
    };
    let (Some(id), Some(session), Some(received)) = (
        text(&entry["id"]),
        text(&entry["session"]),
        entry["receivedAt"].as_u64(),
    ) else {
        return Err(malformed(path));
    };
    let request = entry["request"].clone();
    if entry["version"] != INBOX_VERSION
        || path.file_stem().and_then(|s| s.to_str()) != Some(id.as_str())
        || entry["run"] != run
        || request["op"] != "usage"
        || request["session"] != entry["session"]
        || request["parentSession"] != entry["parentSession"]
    {
        return Err(malformed(path));
    }
    Ok(Saved {
        id,
        session,
        parent,
        offer,
        received,
        request,
    })
}

/// Apply one saved report. `before` is the size of `usage.jsonl` when an earlier drain began to
/// apply this report and stopped. Its records then count once: a whole append stays, a partial
/// one is cut off and written again. The inner result is the report's own outcome.
fn apply(
    common_dir: &Path,
    run_dir: &Path,
    inbox: &Path,
    saved: &Saved,
    before: Option<u64>,
) -> Result<Result<Value, Refusal>, Refusal> {
    let failed = |refusal: Refusal| {
        Refusal::new(
            "usage-inbox",
            format!(
                "A saved usage report could not be applied: {}",
                refusal.message
            ),
            format!(
                "{} The report stays saved in {}.",
                refusal.next,
                inbox.display()
            ),
        )
    };
    let (records, skipped) = match prepare(run_dir, &saved.request, saved.received) {
        Ok(prepared) => prepared,
        Err(refusal) if FINAL.contains(&refusal.code) => return Ok(Err(refusal)),
        Err(refusal) => return Err(failed(refusal)),
    };
    let path = run_dir.join("usage.jsonl");
    let size = |path: &Path| match std::fs::metadata(path) {
        Ok(metadata) => Ok(metadata.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(inbox_io(path, &e)),
    };
    let mut appended = false;
    if let Some(before) = before {
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(inbox_io(&path, &e)),
        };
        let tail = usize::try_from(before)
            .ok()
            .and_then(|start| bytes.get(start..))
            .unwrap_or_default();
        let expected = lines(&records);
        if tail.starts_with(&expected) {
            appended = true;
        } else if expected.starts_with(tail) {
            if !tail.is_empty() {
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .and_then(|file| {
                        file.set_len(before)?;
                        file.sync_all()
                    })
                    .map_err(|e| inbox_io(&path, &e))?;
            }
        } else {
            return Err(Refusal::new(
                "usage-inbox",
                format!(
                    "usage.jsonl changed after the saved usage report {} was partly applied, so its outcome is unknown.",
                    saved.id
                ),
                format!(
                    "Ask the owner to inspect usage.jsonl and the report in {}. To keep usage.jsonl as it is, move the report out of the run folder, then retry.",
                    inbox.display()
                ),
            ));
        }
    }
    if !appended {
        let marker = json!({"version": INBOX_VERSION, "id": saved.id, "size": size(&path)?});
        adlc_evidence::write_atomic(&inbox.join(APPLYING), marker.to_string().as_bytes())
            .map_err(|e| inbox_io(inbox, &e))?;
        match commit(run_dir, &records) {
            Ok(()) => {}
            Err(refusal) if FINAL.contains(&refusal.code) => return Ok(Err(refusal)),
            Err(refusal) => return Err(failed(refusal)),
        }
    }
    if let Some(parent) = &saved.parent {
        crate::state::record_parent(common_dir, &saved.session, parent)
            .map_err(|e| inbox_io(&crate::state::sessions_dir(common_dir), &e))?;
        // A background dispatch reports its child at once. The binding names the offer that
        // was open when the report arrived, so a late report never binds a newer dispatch.
        if let Some(offer) = saved.offer
            && saved.request["dispatch"].is_object()
        {
            crate::dispatch_state::record_child_of_offer(
                run_dir,
                &saved.session,
                parent,
                offer,
                saved.received,
            )
            .map_err(|e| inbox_io(run_dir, &e))?;
        }
    }
    Ok(Ok(applied(skipped)))
}

/// Apply the saved reports of a run in the order they arrived, then remove them. The caller
/// holds the run lock. Returns the outcome of each report by id. A report that cannot be
/// applied stays saved, and the drain refuses with the next action.
pub(crate) fn drain(
    common_dir: &Path,
    run_dir: &Path,
    run: &str,
) -> Result<std::collections::BTreeMap<String, Result<Value, Refusal>>, Refusal> {
    let inbox = run_dir.join(INBOX);
    let mut outcomes = std::collections::BTreeMap::new();
    let mut names = Vec::new();
    match std::fs::read_dir(&inbox) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(outcomes),
        Err(e) => return Err(inbox_io(&inbox, &e)),
        Ok(entries) => {
            for entry in entries {
                let name = entry
                    .map_err(|e| inbox_io(&inbox, &e))?
                    .file_name()
                    .to_string_lossy()
                    .into_owned();
                // Temporary files of an atomic write start with a dot or end in `.tmp`.
                if name.ends_with(".json") && !name.starts_with('.') && name != APPLYING {
                    names.push(name);
                }
            }
        }
    }
    names.sort();
    let marker = inbox.join(APPLYING);
    let mut applying = match std::fs::read(&marker) {
        Ok(bytes) => {
            let value: Value = serde_json::from_slice(&bytes).map_err(|_| malformed(&marker))?;
            match (
                value["version"].as_u64(),
                value["id"].as_str(),
                value["size"].as_u64(),
            ) {
                (Some(INBOX_VERSION), Some(id), Some(size)) => Some((format!("{id}.json"), size)),
                _ => return Err(malformed(&marker)),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(inbox_io(&marker, &e)),
    };
    if let Some((name, _)) = &applying {
        // The report that an earlier drain was applying goes first: its records may already
        // be in usage.jsonl. Without it, only its removal was left.
        if let Some(index) = names.iter().position(|n| n == name) {
            let name = names.remove(index);
            names.insert(0, name);
        } else {
            remove(&marker)?;
            applying = None;
        }
    }
    for name in names {
        let path = inbox.join(&name);
        let saved = read_saved(&path, run)?;
        let before = applying
            .take()
            .filter(|(applying, _)| *applying == name)
            .map(|(_, size)| size);
        let outcome = apply(common_dir, run_dir, &inbox, &saved, before)?;
        remove(&path)?;
        remove(&marker)?;
        outcomes.insert(saved.id, outcome);
    }
    Ok(outcomes)
}

fn remove(path: &Path) -> Result<(), Refusal> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(inbox_io(path, &e)),
        _ => Ok(()),
    }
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
    summary_from(run_dir, entries, state, now, None)
}

/// [`summary`] for a part of the log. `started` is when the part starts: harness messages
/// before it count in no step. Without it, the first accepted `start` of `entries` starts it.
pub(crate) fn summary_from(
    run_dir: &Path,
    entries: &[Value],
    state: &RunState,
    now: u64,
    started: Option<u64>,
) -> Value {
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
    let started = started.or_else(|| {
        entries
            .iter()
            .find(|e| e["request"]["op"] == "start" && e["reply"]["ok"] == true)
            .and_then(|e| e["ts"].as_u64())
    });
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
            Some(
                "start"
                    | "next"
                    | "done"
                    | "answer"
                    | "turn-ended"
                    | "approve"
                    | "reopen"
                    | "resume"
                    | "confirm"
                    | "leader-answer"
            )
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
            .chain(std::iter::once(&reply["refusal"]["dispatch"]))
            .chain(
                reply["refusal"]["dispatches"]
                    .as_array()
                    .into_iter()
                    .flatten(),
            );
        for dispatch in named {
            if let (Some(brief), Some(role)) =
                (dispatch["brief"].as_str(), dispatch["role"].as_str())
            {
                let sha = adlc_evidence::lower_hex(&Sha256::digest(brief.as_bytes()));
                // A reviewer that `mutation` issues is a pre-reviewer of the later `review`:
                // its usage counts under `review` (contract §6, "`mutation`: pre-review").
                let pre_review = step == "mutation" && role.starts_with("reviewer.");
                let charged_step = if pre_review { "review" } else { step };
                let model = dispatch["model"].as_str().unwrap_or_default();
                unique.insert((
                    charged_step.to_owned(),
                    sha.clone(),
                    role.to_owned(),
                    model.to_owned(),
                    pre_review,
                ));
                if let Some(gateway) = dispatch["gatewayModel"]
                    .as_str()
                    .filter(|g| !g.is_empty() && *g != model)
                {
                    unique.insert((
                        charged_step.to_owned(),
                        sha,
                        role.to_owned(),
                        gateway.to_owned(),
                        pre_review,
                    ));
                }
            }
        }
    }
    let briefs: Vec<_> = unique
        .iter()
        .map(|(step, sha, role, model, charged)| IssuedBrief {
            step,
            sha256: sha,
            role,
            model,
            charged: *charged,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch_state;
    use std::fs;

    const RECEIVED: u64 = 1_000;

    fn report(session: &str, parent: Option<&str>, dispatch: bool) -> Value {
        json!({"op":"usage","session":session,"parentSession":parent,"source":"opencode",
            "semantics":"opencode-v2",
            "dispatch":if dispatch {
                json!({"call":"call-1","agent":"general","model":null,"briefSha256":null,"startedAt":1})
            } else {
                Value::Null
            },
            "messages":[{"id":"m1","time":{"created":1},"error":false}]})
    }

    fn marker(dir: &Path, id: &str, size: u64) {
        fs::write(
            dir.join(INBOX).join(APPLYING),
            json!({"version":INBOX_VERSION,"id":id,"size":size}).to_string(),
        )
        .unwrap();
    }

    fn usage_bytes(dir: &Path) -> Vec<u8> {
        fs::read(dir.join("usage.jsonl")).unwrap_or_default()
    }

    fn saved(dir: &Path) -> Vec<String> {
        fs::read_dir(dir.join(INBOX))
            .map(|entries| {
                entries
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .filter(|name| name.ends_with(".json"))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Each row prepares one run folder, drains it and names what must hold after.
    #[test]
    fn drain_applies_each_saved_report_once() {
        let rows = [
            "pending",
            "appended-before-removal",
            "partial-append",
            "removal-only-left",
            "unknown-outcome",
            "malformed",
            "other-version",
            "dispatch-bound",
            "newer-dispatch",
            "inbox-full",
        ];
        for row in rows {
            let common = crate::testutil::temp_dir(&format!("usage-common-{row}"));
            let dir = crate::testutil::temp_dir(&format!("usage-inbox-{row}"));
            let request = report("child", Some("holder"), false);
            let (records, _) = prepare(&dir, &request, RECEIVED).unwrap();
            let expected = lines(&records);
            let mut offer = None;
            if matches!(row, "dispatch-bound" | "newer-dispatch") {
                dispatch_state::record_offer(&dir, "build", 1, "builder", "holder").unwrap();
                dispatch_state::record_start(&dir, "holder", None, "task").unwrap();
                offer = dispatch_state::snapshot(&dir).map(|record| record.offer());
            }
            let request = report("child", Some("holder"), offer.is_some());
            if row == "inbox-full" {
                fs::create_dir(dir.join(INBOX)).unwrap();
                for index in 0..MAX_INBOX_ENTRIES {
                    fs::write(dir.join(INBOX).join(format!(".full-{index}")), b"").unwrap();
                }
                let refusal = enqueue(
                    &dir,
                    "T-1",
                    "child",
                    Some("holder"),
                    None,
                    RECEIVED,
                    &request,
                )
                .unwrap_err();
                assert_eq!(refusal.code, "usage-file-full", "{row}");
                assert!(dir.join(FULL_MARKER).exists(), "{row}");
                assert!(saved(&dir).is_empty(), "{row}");
                continue;
            }
            let received = if offer.is_some() {
                now_millis()
            } else {
                RECEIVED
            };
            let id = enqueue(
                &dir,
                "T-1",
                "child",
                Some("holder"),
                offer,
                received,
                &request,
            )
            .unwrap();
            assert!(
                usage_bytes(&dir).is_empty(),
                "{row}: a saved report is not applied"
            );
            let entry = dir.join(INBOX).join(format!("{id}.json"));
            match row {
                "appended-before-removal" => {
                    marker(&dir, &id, 0);
                    commit(&dir, &records).unwrap();
                }
                "partial-append" => {
                    marker(&dir, &id, 0);
                    fs::write(dir.join("usage.jsonl"), &expected[..expected.len() / 2]).unwrap();
                }
                "removal-only-left" => {
                    commit(&dir, &records).unwrap();
                    fs::remove_file(&entry).unwrap();
                    marker(&dir, &id, 0);
                }
                "unknown-outcome" => {
                    marker(&dir, &id, 0);
                    fs::write(dir.join("usage.jsonl"), b"{\"other\":true}\n").unwrap();
                }
                "malformed" => fs::write(&entry, b"not json").unwrap(),
                "other-version" => {
                    let mut value: Value =
                        serde_json::from_slice(&fs::read(&entry).unwrap()).unwrap();
                    value["version"] = json!(INBOX_VERSION + 1);
                    fs::write(&entry, value.to_string()).unwrap();
                }
                "newer-dispatch" => {
                    let path = dir.join("dispatch.json");
                    let mut value: Value =
                        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    value["offeredAt"] = json!(offer.unwrap() + 1);
                    fs::write(&path, value.to_string()).unwrap();
                }
                _ => {}
            }
            let result = drain(&common, &dir, "T-1");
            if matches!(row, "unknown-outcome" | "malformed" | "other-version") {
                let refusal = result.unwrap_err();
                assert_eq!(refusal.code, "usage-inbox", "{row}");
                assert!(!refusal.next.is_empty(), "{row}");
                assert!(entry.exists(), "{row}: a refused report stays saved");
                continue;
            }
            let outcomes = result.unwrap();
            assert!(saved(&dir).is_empty(), "{row}: {:?}", saved(&dir));
            if row == "removal-only-left" {
                assert!(outcomes.is_empty(), "{row}");
                assert_eq!(
                    usage_bytes(&dir),
                    expected,
                    "{row}: no cut and no second append"
                );
                continue;
            }
            assert_eq!(outcomes[&id].as_ref().unwrap()["ok"], true, "{row}");
            let applied = usage_bytes(&dir);
            assert_eq!(
                String::from_utf8_lossy(&applied).lines().count(),
                records.len() + usize::from(offer.is_some()),
                "{row}: each record once"
            );
            if offer.is_none() {
                assert_eq!(applied, expected, "{row}");
            }
            assert_eq!(
                crate::state::parent_of(&common, "child").as_deref(),
                Some("holder"),
                "{row}"
            );
            let child = dispatch_state::snapshot(&dir).and_then(|record| record.child);
            let bound = (row == "dispatch-bound").then_some("child");
            assert_eq!(child.as_deref(), bound, "{row}");
        }
    }
}
