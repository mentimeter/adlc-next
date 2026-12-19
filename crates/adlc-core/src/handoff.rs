//! The hand-off of a `start` to a fresh session (contract §7.2, "A long chat at `start`").
//!
//! When the owner chooses a fresh session after a `long-chat` refusal, the core saves a one-time
//! record in the shared git folder: the request of the refused `start` word for word, the
//! agent's summary as context, the per-run fields, the branch and the checkout. No run opens.
//! In the fresh session, `start` with `handoff` loads the record once and starts from it.

use crate::git::Repo;
use crate::refusal::Refusal;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The `start` field that loads a saved hand-off.
pub(crate) const FIELD: &str = "handoff";

/// The `start` field with the owner's answer to the long-chat question.
pub(crate) const ANSWER_FIELD: &str = "longChat";

/// The answer that saves a hand-off for a fresh session.
pub(crate) const FRESH_SESSION: &str = "fresh-session";

/// The chat command option that names a hand-off.
pub(crate) const COMMAND_FLAG: &str = "--handoff";

/// The `start` fields that a hand-off keeps for the fresh session, word for word.
const KEPT_FIELDS: &[&str] = &["artifacts", "diagram", crate::run_models::FIELD];

/// How long a saved hand-off stays usable.
const LIFETIME_MS: u64 = 24 * 60 * 60 * 1000;

const SCHEMA: &str = "adlc.handoff/1";

/// The length of a hand-off id, in lower-case hex digits.
const ID_LEN: usize = 32;

fn folder(common_dir: &Path) -> PathBuf {
    common_dir.join("adlc-next").join("handoffs")
}

fn record_path(common_dir: &Path, id: &str) -> PathBuf {
    folder(common_dir).join(format!("{id}.json"))
}

fn used_path(common_dir: &Path, id: &str) -> PathBuf {
    folder(common_dir).join(format!("{id}.used"))
}

fn valid_id(id: &str) -> bool {
    id.len() == ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn new_id() -> String {
    let seed = format!(
        "{}:{}:{}",
        crate::ids::new_ticket_id(),
        std::process::id(),
        crate::engine::now_millis()
    );
    adlc_evidence::lower_hex(&Sha256::digest(seed.as_bytes()))[..ID_LEN].to_string()
}

/// The digest that binds a record's fields, so an edited record refuses.
fn digest(record: &Map<String, Value>) -> String {
    let mut body = record.clone();
    body.remove("digest");
    adlc_evidence::lower_hex(&Sha256::digest(Value::Object(body).to_string().as_bytes()))
}

/// The id that `/adlc-next --handoff <id>` names, or `None` for other command text.
pub(crate) fn command_id(arguments: &str) -> Option<&str> {
    let mut words = arguments.split_whitespace();
    (words.next() == Some(COMMAND_FLAG))
        .then(|| words.next())
        .flatten()
        .filter(|_| words.next().is_none())
}

/// The command that the fresh session sends.
fn command(id: &str) -> String {
    format!("/adlc-next {COMMAND_FLAG} {id}")
}

/// Whether this `start` carries the owner's answer for a fresh session.
pub(crate) fn fresh_session(obj: &Map<String, Value>) -> Result<bool, Refusal> {
    match obj.get(ANSWER_FIELD) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::String(answer)) if answer == FRESH_SESSION => Ok(true),
        Some(_) => Err(Refusal::new(
            "bad-request",
            format!("`{ANSWER_FIELD}` must be `{FRESH_SESSION}`."),
            format!(
                "Pass `{ANSWER_FIELD}` as `{FRESH_SESSION}` when the owner chose a fresh session after a long-chat refusal, or omit it."
            ),
        )),
    }
}

/// Saves the hand-off for a fresh session and returns the reply. The request is the request of
/// the refused `start`, so the agent cannot replace the owner's words here.
pub(crate) fn save(
    repo: &Repo,
    session: &str,
    request: Option<&str>,
    context: Option<&str>,
    obj: &Map<String, Value>,
) -> Result<Value, Refusal> {
    let Some(asked) = crate::long_chat::asked_request(&repo.common_dir, session) else {
        return Err(Refusal::new(
            "bad-request",
            "adlc-next did not ask about a long chat in this session.",
            format!(
                "Call start without `{ANSWER_FIELD}`. Pass it only after a long-chat refusal, when the owner chose a fresh session."
            ),
        ));
    };
    let request = match asked {
        Some(asked) if request.is_some_and(|request| request.trim() != asked.trim()) => {
            return Err(Refusal::new(
                "bad-request",
                "The request differs from the request of the start that asked about the long chat.",
                "Call start again with the same request word for word, the summary as context, and `longChat` set to `fresh-session`.",
            ));
        }
        Some(asked) => Some(asked),
        None => request.map(str::to_owned),
    };
    let fields: Map<String, Value> = KEPT_FIELDS
        .iter()
        .filter_map(|name| {
            obj.get(*name)
                .filter(|value| !value.is_null())
                .map(|value| ((*name).to_owned(), value.clone()))
        })
        .collect();
    let id = new_id();
    let now = crate::engine::now_millis();
    let mut record = Map::new();
    record.insert("schema".into(), json!(SCHEMA));
    record.insert("id".into(), json!(id));
    record.insert("request".into(), json!(request));
    record.insert("context".into(), json!(context));
    record.insert("fields".into(), Value::Object(fields));
    record.insert("branch".into(), json!(repo.branch));
    record.insert("directory".into(), json!(repo.top));
    record.insert("commonDir".into(), json!(repo.common_dir));
    record.insert("createdAt".into(), json!(now));
    record.insert("expiresAt".into(), json!(now + LIFETIME_MS));
    let sum = digest(&record);
    record.insert("digest".into(), json!(sum));
    let path = record_path(&repo.common_dir, &id);
    let io = |error: &std::io::Error| {
        Refusal::new(
            "state-io",
            format!(
                "Could not save the hand-off for a fresh session at {}: {error}.",
                path.display()
            ),
            "Make the shared git folder writable, then call start again with the same fields.",
        )
    };
    std::fs::create_dir_all(folder(&repo.common_dir)).map_err(|e| io(&e))?;
    adlc_evidence::write_atomic(&path, Value::Object(record).to_string().as_bytes())
        .map_err(|e| io(&e))?;
    let command = command(&id);
    let mut fresh = json!({
        "id": id,
        "command": command,
        "directory": repo.top,
    });
    let text = if crate::worktree::Host::detect() == crate::worktree::Host::OpenChamber {
        fresh["action"] = json!({
            "tool": "openchamber",
            "action": "session.create",
            "parameters": {"directory": repo.top},
        });
        format!(
            "adlc-next saved the request and your summary for a fresh session. No run opened here. \
             Call OpenChamber's session.create with freshSession.action.parameters, then send `{command}`, word for word, as the first message of the new session. \
             If you cannot, tell the owner in one short message to open a new session in {} and send `{command}` there. They paste no summary. Do not call start here.",
            repo.top.display()
        )
    } else {
        format!(
            "adlc-next saved the request and your summary for a fresh session. No run opened here. \
             Tell the owner in one short message to open a new session in {} and send `{command}` there. They paste no summary. Do not call start here.",
            repo.top.display()
        )
    };
    Ok(json!({"ok": true, "freshSession": fresh, "text": text}))
}

fn refuse(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "handoff-invalid",
        message,
        "Ask the owner to send their /adlc-next request in this session, and call start with it.",
    )
}

/// A loaded hand-off: the `start` fields to use in place of the `handoff` field.
pub(crate) struct Loaded {
    pub id: String,
    pub obj: Map<String, Value>,
}

/// Loads the hand-off that `obj` names and returns the `start` fields of the fresh session.
/// An unknown, edited, used or expired id, or one from another repository or branch, refuses.
pub(crate) fn load(repo: &Repo, obj: &Map<String, Value>) -> Result<Option<Loaded>, Refusal> {
    let id = match obj.get(FIELD) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(id)) => id.trim(),
        Some(_) => return Err(refuse("The hand-off id is not text.")),
    };
    if obj
        .get("request")
        .is_some_and(|request| request.as_str().is_some_and(|text| !text.trim().is_empty()))
    {
        return Err(Refusal::new(
            "bad-request",
            "A start with `handoff` takes the request from the hand-off.",
            "Call start with `handoff` and no request.",
        ));
    }
    if !valid_id(id) {
        return Err(refuse(format!("`{id}` is not a hand-off id.")));
    }
    if used_path(&repo.common_dir, id).exists() {
        return Err(refuse(format!("The hand-off {id} was already used.")));
    }
    let bytes = std::fs::read(record_path(&repo.common_dir, id))
        .map_err(|_| refuse(format!("This repository has no hand-off {id}.")))?;
    let Some(record) = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .filter(|record| {
            record.get("schema") == Some(&json!(SCHEMA))
                && record.get("id") == Some(&json!(id))
                && record.get("digest") == Some(&json!(digest(record)))
        })
    else {
        return Err(refuse(format!(
            "The hand-off {id} was changed after it was saved."
        )));
    };
    if record.get("commonDir") != Some(&json!(repo.common_dir)) {
        return Err(refuse(format!(
            "The hand-off {id} belongs to another repository."
        )));
    }
    if record["expiresAt"]
        .as_u64()
        .is_none_or(|end| crate::engine::now_millis() > end)
    {
        return Err(refuse(format!("The hand-off {id} expired.")));
    }
    if record.get("branch") != Some(&json!(repo.branch)) {
        return Err(Refusal::new(
            "handoff-invalid",
            format!("The hand-off {id} belongs to another branch."),
            format!(
                "Switch this checkout to branch `{}`, then send the same command again.",
                record["branch"].as_str().unwrap_or_default()
            ),
        ));
    }
    let mut start: Map<String, Value> = obj
        .iter()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                FIELD | ANSWER_FIELD | "request" | crate::long_chat::FIELD
            )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if let Some(request) = record["request"].as_str() {
        start.insert("request".into(), json!(request));
    }
    // The summary stays the agent's text, kept apart from the request.
    if let Some(context) = record["context"].as_str() {
        start.insert(crate::start_context::FIELD.into(), json!(context));
    }
    for (name, value) in record["fields"].as_object().into_iter().flatten() {
        if KEPT_FIELDS.contains(&name.as_str()) {
            start.entry(name.clone()).or_insert_with(|| value.clone());
        }
    }
    Ok(Some(Loaded {
        id: id.to_owned(),
        obj: start,
    }))
}

/// Marks the hand-off used once its `start` succeeded, so it never starts twice.
pub(crate) fn mark_used(repo: &Repo, id: &str) {
    let _ = std::fs::rename(
        record_path(&repo.common_dir, id),
        used_path(&repo.common_dir, id),
    );
}
