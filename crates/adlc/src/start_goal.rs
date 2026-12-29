//! The question before a run that names no work (contract §7.2, "The start context").
//!
//! A new-run request such as `New run` names no change. Before any run, folder or worktree
//! exists, ADLC asks the owner what the run should change. It saves the start call for the
//! session. The owner's own words come back through `answer` and become the request of a
//! normal `start`. The one option stops: nothing starts.

use crate::git::Repo;
use crate::refusal::Refusal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// Every question id starts with this.
pub const PREFIX: &str = "start-goal-";
/// The one option: no run starts.
pub const STOP: &str = "Stop, I'm not ready";
/// The `start` field in which the agent says how it reads the owner's words.
pub const FIELD: &str = "requestKind";
/// The value of [`FIELD`] for words that ask to start a run but name no change.
pub const NO_CHANGE: &str = "no-change";
/// The adapters' description of [`FIELD`]. The OpenCode adapter holds the same sentence.
pub const FIELD_HINT: &str = "Only for start: no-change when the owner's words ask to start a run but name no change to make, such as New run or let's do something. Still pass their words as request, word for word. ADLC then asks the owner what the run should change.";

/// Whether the start call says that its request names no change: the agent's reading in
/// [`FIELD`], or, as a fallback, a short new-run phrase such as `New run`. A request with a
/// web link or an issue reference names work, so it never names no change.
pub(crate) fn names_no_change(
    obj: &Map<String, Value>,
    request: Option<&str>,
) -> Result<bool, Refusal> {
    let flagged = match obj.get(FIELD) {
        None | Some(Value::Null) => false,
        Some(Value::String(kind)) if kind == NO_CHANGE => true,
        Some(_) => {
            return Err(Refusal::new(
                "bad-request",
                format!("`{FIELD}` must be `{NO_CHANGE}`."),
                format!(
                    "Set `{FIELD}` to `{NO_CHANGE}` when the owner's words name no change, or leave it out."
                ),
            ));
        }
    };
    Ok(request
        .is_some_and(|text| !holds_work(text) && (flagged || crate::start_context::new_run(text))))
}

/// Whether the request holds a web link or names an issue.
fn holds_work(request: &str) -> bool {
    !crate::links::find(request).is_empty()
        || crate::named_issue::first(request).is_some()
        || request.split_whitespace().any(|word| {
            crate::named_issue::linear_key(
                word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-'),
            )
        })
}

/// The question that the owner sees.
pub const QUESTION: &str =
    "What should this run change? Name the goal, and the app, package or issue if you know it.";

#[derive(Serialize, Deserialize)]
struct Pending {
    id: String,
    session: String,
    /// The start call, without its request.
    start: Map<String, Value>,
}

/// The owner's answer.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// The owner's words: the request of the run.
    Goal(String),
    /// No run starts.
    Stop,
}

fn file(repo: &Repo, session: &str) -> PathBuf {
    repo.common_dir
        .join("adlc-next")
        .join("start-goal")
        .join(format!(
            "{}.json",
            adlc_evidence::lower_hex(&Sha256::digest(session.as_bytes()))
        ))
}

fn io_error(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "start-goal-io",
        format!("Cannot read or save the question about what the run should change: {error}."),
        "Check the shared git folder, then ask the owner what to change and call start with their words.",
    )
}

/// The reply that asks the question of `pending`.
fn reply(pending: &Pending) -> Value {
    let id = &pending.id;
    let question = crate::state::Question {
        id: id.clone(),
        text: QUESTION.into(),
        options: vec![STOP.into()],
        ..Default::default()
    };
    let prompt = crate::engine::pre_run_question_prompt(
        crate::engine::start_reports_questions(&pending.start),
        &question,
    );
    let text = if prompt.is_some() {
        format!(
            "Do not call start yet. Call the question tool with questionPrompt.args exactly. The owner answers in their own words, or picks the option {STOP}. Do not answer for the owner. Then call adlc_next with action answer, question {id}, with the option they pick in text and the owner's words in reply, word for word. If the owner dismisses the form or replies in chat instead, ask the question in chat and submit that same answer."
        )
    } else {
        format!(
            "Do not call start yet. Ask the owner this one question word for word. They answer in their own words, or pick the option {STOP}. Do not answer for the owner. After asking, end your turn. Then call adlc_next with action answer, question {id}, and the owner's words in reply, word for word."
        )
    };
    let mut reply = json!({
        "ok": true,
        "waitingFor": "owner",
        "text": text,
        "questions": [{
            "id": id,
            "text": QUESTION,
            "options": [STOP],
            "freeText": true,
        }],
    });
    if let Some(prompt) = prompt {
        reply["questionPrompt"] = prompt;
    }
    reply
}

/// Saves the question for this session, replacing an older one, and returns the reply.
pub fn ask(repo: &Repo, session: &str, start: &Map<String, Value>) -> Result<Value, Refusal> {
    let id = format!("{PREFIX}{}", crate::forward::create().map_err(io_error)?.0);
    let mut start = start.clone();
    // The owner's answer names the work, so the resumed start carries neither field.
    start.remove("request");
    start.remove(FIELD);
    let pending = Pending {
        id: id.clone(),
        session: session.into(),
        start,
    };
    let path = file(repo, session);
    std::fs::create_dir_all(path.parent().expect("a folder")).map_err(io_error)?;
    adlc_evidence::write_atomic(&path, &serde_json::to_vec(&pending).expect("serializable"))
        .map_err(io_error)?;
    Ok(reply(&pending))
}

/// The question again, for `next` while it waits.
pub fn peek(repo: &Repo, session: &str) -> Option<Value> {
    let pending: Pending =
        serde_json::from_slice(&std::fs::read(file(repo, session)).ok()?).ok()?;
    (pending.session == session).then(|| reply(&pending))
}

/// Removes this session's question, if any.
pub fn clear(repo: &Repo, session: &str) {
    let _ = std::fs::remove_file(file(repo, session));
}

/// Reads the owner's answer and removes the question. Returns the answer and the saved
/// start call.
pub fn take(
    repo: &Repo,
    session: &str,
    obj: &Map<String, Value>,
) -> Result<(Answer, Map<String, Value>), Refusal> {
    let id = obj
        .get("question")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let again = "Ask the owner what the run should change, then call start with their words.";
    let path = file(repo, session);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Refusal::new(
                "start-goal-missing",
                format!("No question {id} waits in this session."),
                again,
            ));
        }
        Err(error) => return Err(io_error(error)),
    };
    let pending: Pending = serde_json::from_slice(&bytes).map_err(|error| {
        clear(repo, session);
        io_error(error)
    })?;
    if pending.id != id || pending.session != session {
        return Err(Refusal::new(
            "start-goal-missing",
            format!("No question {id} waits in this session."),
            format!("Use question {}, or: {again}", pending.id),
        ));
    }
    // The request is the owner's own words, so `reply` comes first.
    let words = obj
        .get("reply")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .or_else(|| obj.get("text").and_then(Value::as_str))
        .unwrap_or_default()
        .trim();
    if words.is_empty() {
        return Err(Refusal::new(
            "not-an-answer",
            "The answer is empty.",
            "Pass the owner's words in reply.",
        ));
    }
    let answer = if stops(words) {
        Answer::Stop
    } else {
        Answer::Goal(words.to_owned())
    };
    clear(repo, session);
    Ok((answer, pending.start))
}

/// Whether the owner's words pick the stop option.
fn stops(words: &str) -> bool {
    let plain: String = words
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '\'')
        .collect::<String>()
        .to_lowercase();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let option = STOP
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '\'')
        .collect::<String>()
        .to_lowercase();
    plain == option.split_whitespace().collect::<Vec<_>>().join(" ")
        || matches!(
            plain.as_str(),
            "stop" | "1" | "not ready" | "i'm not ready" | "cancel"
        )
}

#[cfg(test)]
mod tests {
    use super::stops;

    #[test]
    fn only_the_stop_option_stops() {
        for (words, expected) in [
            ("Stop, I'm not ready", true),
            ("stop", true),
            ("Stop.", true),
            ("1", true),
            ("not ready", true),
            ("Stop the export from timing out", false),
            ("Add CSV export to the dashboard", false),
        ] {
            assert_eq!(stops(words), expected, "{words}");
        }
    }
}
