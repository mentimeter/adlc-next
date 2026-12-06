//! The session model of a Claude Code session, read from the session's own transcript
//! (contract §8, "The session model under Claude Code").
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
    model_in(&bytes, session)
}

/// The model of the last main-thread assistant message in a transcript's bytes.
///
/// - Each complete line is one JSON object. A last line without a line end is still being
///   written, so it is skipped.
/// - Each `user` and `assistant` entry has `sessionId` equal to `session`.
/// - An entry with `isSidechain: true` belongs to a subagent and is skipped.
/// - A main-thread assistant entry has `message.model`, a valid model name, or the
///   synthetic model, which is skipped.
pub fn model_in(bytes: &[u8], session: &str) -> Result<String, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the transcript is not UTF-8 text")?;
    let complete = match text.rfind('\n') {
        Some(end) => &text[..end],
        None => "",
    };
    let mut model = None;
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
        if kind != Some("assistant") || sidechain {
            continue;
        }
        match entry["message"]["model"].as_str() {
            Some(SYNTHETIC_MODEL) => {}
            Some(name) if valid_model(name) => model = Some(name.to_string()),
            _ => {
                return Err(format!(
                    "the assistant message on line {number} of the transcript has no valid model"
                ));
            }
        }
    }
    model.ok_or_else(|| "the transcript has no assistant message with a model yet".to_string())
}
