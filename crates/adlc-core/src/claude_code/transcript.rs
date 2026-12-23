//! The session model and the chat size of a Claude Code session, read from the session's own
//! transcript (contract §8, "The session model under Claude Code" and "The chat size at `start`").
//!
//! Claude Code hooks carry no model. The transcript does: each assistant message names the
//! model that wrote it. The session-start hook records the transcript path that Claude Code
//! gave it, and `start` and `next` read the model from that file. The agent can write the
//! file, so the model is a note only. It never changes a gate decision. Any doubt about the
//! path or the content gives no model, and the run records the model as unknown.

use serde_json::Value;
use std::io::Read;
use std::path::{Component, Path};

/// A larger transcript is not read. The run then records the model as unknown.
pub const MAX_TRANSCRIPT_BYTES: u64 = 64 * 1024 * 1024;

/// The longest model name that the core takes from a transcript.
const MAX_MODEL_CHARS: usize = 128;

/// The longest session id that can name a transcript file.
const MAX_SESSION_CHARS: usize = 128;

/// The model that Claude Code writes on a message that no model wrote.
const SYNTHETIC_MODEL: &str = "<synthetic>";

/// Whether `session` is a plain session id: ASCII letters, digits, `-` and `_` only. A
/// subagent's child session `<session_id>:<agent_id>` is not one.
fn plain_session(session: &str) -> bool {
    !session.is_empty()
        && session.len() <= MAX_SESSION_CHARS
        && session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Whether `model` is a model name that the core records: 1 to 128 ASCII letters, digits
/// and `.`, `-`, `_`, `:`, `/`, `@`.
pub fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= MAX_MODEL_CHARS
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:/@".contains(&b))
}

/// Checks that `path` has the shape of the transcript of `session`:
/// `<folder>/projects/<project>/<session>.jsonl`, absolute, with no `.` or `..` part.
/// It reads no file.
pub fn check_path(path: &Path, session: &str) -> Result<(), String> {
    if !plain_session(session) {
        return Err(format!(
            "the session id `{session}` is not a plain Claude Code session id, so no transcript belongs to it"
        ));
    }
    let shown = path.display();
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
    {
        return Err(format!(
            "the transcript path {shown} is not an absolute path without `.` or `..` parts"
        ));
    }
    let expected = format!("{session}.jsonl");
    let name_ok = path.file_name().and_then(|n| n.to_str()) == Some(expected.as_str());
    let projects_ok = path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        == Some("projects");
    if !name_ok || !projects_ok {
        return Err(format!(
            "the transcript path {shown} is not `<folder>/projects/<project>/{expected}`, the transcript of this session"
        ));
    }
    Ok(())
}

/// The model of the last main-thread assistant message in the transcript at `path`, which
/// must be the transcript of `session`. `Err` says why the model is unknown.
pub fn session_model(path: &Path, session: &str) -> Result<String, String> {
    model_in(&read(path, session)?, session)
}

/// The bytes of the transcript at `path`, which must be the transcript of `session`. `Err`
/// says why the core does not read it.
pub fn read(path: &Path, session: &str) -> Result<Vec<u8>, String> {
    check_path(path, session)?;
    let real = path
        .canonicalize()
        .map_err(|e| format!("cannot read the transcript {}: {e}", path.display()))?;
    // The real file must have the same shape, so a link cannot point at another file.
    check_path(&real, session)?;
    let meta = std::fs::symlink_metadata(&real)
        .map_err(|e| format!("cannot read the transcript {}: {e}", real.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!(
            "the transcript {} is not a regular file",
            real.display()
        ));
    }
    let too_large = || {
        format!(
            "the transcript {} is larger than {MAX_TRANSCRIPT_BYTES} bytes, so the core does not read it",
            real.display()
        )
    };
    if meta.len() > MAX_TRANSCRIPT_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&real)
        .and_then(|file| file.take(MAX_TRANSCRIPT_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("cannot read the transcript {}: {e}", real.display()))?;
    if bytes.len() as u64 > MAX_TRANSCRIPT_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Calls `each` with every main-thread assistant entry of a transcript's bytes, in order.
///
/// - Each complete line is one JSON object. A last line without a line end is still being
///   written, so it is skipped.
/// - Each `user` and `assistant` entry has `sessionId` equal to `session`.
/// - An entry with `isSidechain: true` belongs to a subagent and is skipped.
/// - An entry of the synthetic model is skipped.
fn main_thread(
    bytes: &[u8],
    session: &str,
    each: impl FnMut(usize, &Value) -> Result<(), String>,
) -> Result<(), String> {
    entries_of(bytes, session, "assistant", each)
}

/// The texts that the person typed in the main thread of a transcript's bytes, in order: the
/// text of each main-thread `user` entry by the rules of [`main_thread`]. A tool result and an
/// entry with `isMeta: true` are not the person's words, so they give no text.
pub fn owner_texts_in(bytes: &[u8], session: &str) -> Result<Vec<String>, String> {
    let mut texts = Vec::new();
    entries_of(bytes, session, "user", |_, entry| {
        if entry["isMeta"] == true {
            return Ok(());
        }
        match &entry["message"]["content"] {
            Value::String(text) => texts.push(text.clone()),
            Value::Array(parts) => texts.extend(
                parts
                    .iter()
                    .filter(|part| part["type"] == "text")
                    .filter_map(|part| part["text"].as_str().map(str::to_owned)),
            ),
            _ => {}
        }
        Ok(())
    })?;
    Ok(texts)
}

fn entries_of(
    bytes: &[u8],
    session: &str,
    want: &str,
    mut each: impl FnMut(usize, &Value) -> Result<(), String>,
) -> Result<(), String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the transcript is not UTF-8 text")?;
    let complete = match text.rfind('\n') {
        Some(end) => &text[..end],
        None => "",
    };
    for (index, line) in complete.split('\n').enumerate() {
        let number = index + 1;
        if line.trim().is_empty() {
            continue;
        }
        let entry: Value = serde_json::from_str(line)
            .map_err(|_| format!("line {number} of the transcript is not JSON"))?;
        if !entry.is_object() {
            return Err(format!(
                "line {number} of the transcript is not a JSON object"
            ));
        }
        let kind = entry["type"].as_str();
        if !matches!(kind, Some("user" | "assistant")) {
            continue;
        }
        if entry["sessionId"].as_str() != Some(session) {
            return Err(format!(
                "line {number} of the transcript belongs to another session"
            ));
        }
        let sidechain = match entry.get("isSidechain") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return Err(format!(
                    "line {number} of the transcript has an `isSidechain` that is not true or false"
                ));
            }
        };
        if kind != Some(want)
            || sidechain
            || entry["message"]["model"].as_str() == Some(SYNTHETIC_MODEL)
        {
            continue;
        }
        each(number, &entry)?;
    }
    Ok(())
}

/// The model of the last main-thread assistant message in a transcript's bytes
/// ([`main_thread`]). Each such entry has `message.model`, a valid model name.
pub fn model_in(bytes: &[u8], session: &str) -> Result<String, String> {
    let mut model = None;
    main_thread(bytes, session, |number, entry| {
        match entry["message"]["model"].as_str() {
            Some(name) if valid_model(name) => model = Some(name.to_string()),
            _ => {
                return Err(format!(
                    "the assistant message on line {number} of the transcript has no valid model"
                ));
            }
        }
        Ok(())
    })?;
    model.ok_or_else(|| "the transcript has no assistant message with a model yet".to_string())
}

/// The chat size of the last main-thread assistant message with `message.usage` in a
/// transcript's bytes ([`main_thread`]): its input, cache-read and cache-creation tokens,
/// minus the setup size of the first message with usage under the same model. A doubtful
/// transcript or count gives none.
pub fn context_tokens_in(bytes: &[u8], session: &str) -> Option<u64> {
    let mut entries: Vec<(Option<String>, u64)> = Vec::new();
    main_thread(bytes, session, |_, entry| {
        let usage = &entry["message"]["usage"];
        if usage.is_null() {
            return Ok(());
        }
        if !usage.is_object() {
            return Err("the assistant message has a usage count that is not an object".into());
        }
        let count = |field: &str| match usage.get(field) {
            None | Some(Value::Null) => Some(0),
            Some(value) => value.as_u64(),
        };
        let input = usage["input_tokens"]
            .as_u64()
            .ok_or_else(|| "the assistant message has no input count".to_string())?;
        let read = count("cache_read_input_tokens")
            .ok_or_else(|| "the assistant message has an invalid cache read count".to_string())?;
        let write = count("cache_creation_input_tokens").ok_or_else(|| {
            "the assistant message has an invalid cache creation count".to_string()
        })?;
        let total = input
            .checked_add(read)
            .and_then(|total| total.checked_add(write))
            .ok_or_else(|| "the assistant message has an invalid usage count".to_string())?;
        entries.push((entry["message"]["model"].as_str().map(str::to_owned), total));
        Ok(())
    })
    .ok()?;
    let (last_model, last) = entries.last()?;
    let setup = entries
        .iter()
        .find(|(model, _)| match (last_model, model) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        })
        .map(|(_, total)| *total)?;
    Some(last.saturating_sub(setup))
}
