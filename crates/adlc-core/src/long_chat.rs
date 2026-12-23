//! The choice before a run starts in a long chat (contract §7.2, "A long chat at `start`").
//!
//! Each call of the main agent rereads the whole chat. A run that starts in a chat with a long
//! history pays for that history on every later call. The adapter sends the size of the chat at
//! `start`. At or above [`LONG_CHAT_TOKENS`], the core chooses without the owner. When the
//! harness can open a fresh session without the owner, the judge chooses `fresh` or `here`.
//! A `fresh` verdict refuses the first `start` of the session, so the agent hands the run off.
//! Every other case starts the run here, and the run log records why. The choice marks the
//! session, so a repeated `start` in the same session does not choose again.

use crate::refusal::Refusal;
use crate::signals::harness_judge::{Asked, HarnessJudge};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The `start` field: the tokens of the main chat when the run starts.
pub(crate) const FIELD: &str = "contextTokens";

/// The chat size from which `start` chooses where the run starts.
pub(crate) const LONG_CHAT_TOKENS: u64 = 200_000;

/// The refusal code.
pub(crate) const CODE: &str = "long-chat";

/// The size that the adapter sent. An absent or invalid value is unknown.
fn tokens(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64)
}

/// The file that shows that the core chose in `session`. It holds the request of the refused
/// `start`, so a fresh session starts from the owner's words (see [`asked_request`]).
fn marker(common_dir: &Path, session: &str) -> PathBuf {
    common_dir
        .join("adlc-next")
        .join("long-chat")
        .join(adlc_evidence::lower_hex(&Sha256::digest(
            session.as_bytes(),
        )))
}

/// Why a run in a long chat starts here, for the run log.
pub(crate) struct StartsHere {
    pub(crate) tokens: u64,
    pub(crate) reason: String,
    pub(crate) fallback: Option<bool>,
}

impl StartsHere {
    /// The run-log event of the choice.
    pub(crate) fn event(&self) -> Value {
        let mut event = serde_json::json!({
            "ts": crate::engine::now_millis(),
            "event": "long-chat",
            "outcome": "here",
            "tokens": self.tokens,
            "reason": self.reason,
        });
        if let Some(ok) = self.fallback {
            event["fallback"] = serde_json::json!(ok);
        }
        event
    }
}

/// The judges and route of a long-chat choice at `start`.
pub(crate) struct Judges<'a> {
    pub(crate) primary: Option<&'a HarnessJudge>,
    pub(crate) fallback: Option<&'a HarnessJudge>,
    pub(crate) fresh_route: bool,
}

/// Chooses where the first `start` of a long chat in `session` runs. A `fresh` verdict refuses
/// with the hand-off steps for the agent. `Ok(Some(_))` starts the run here and says why. Every
/// other case passes with `Ok(None)`. A marker that cannot be written starts the run here, so
/// the choice never repeats without end.
pub(crate) fn check(
    common_dir: &Path,
    session: &str,
    value: Option<&Value>,
    request: Option<&str>,
    has_context: bool,
    judges: Judges<'_>,
) -> Result<Option<StartsHere>, Refusal> {
    let Judges {
        primary: judge,
        fallback: fallback_judge,
        fresh_route,
    } = judges;
    let Some(tokens) = tokens(value).filter(|tokens| *tokens >= LONG_CHAT_TOKENS) else {
        return Ok(None);
    };
    let path = marker(common_dir, session);
    if path.exists() {
        return Ok(recorded_here(&path));
    }
    let here = |reason: String, fallback: Option<bool>| StartsHere {
        tokens,
        reason,
        fallback,
    };
    let Some(judge) = judge.filter(|_| fresh_route) else {
        let starts = here(
            "No route opens a fresh session without the owner.".into(),
            None,
        );
        mark(&path, request, "here", &starts);
        return Ok(Some(starts));
    };
    let verdict = match judge.ask(
        &crate::decision_judge::long_chat_packet(request, has_context, false),
        crate::session_title::LONG_CHAT_JUDGE,
        "The long-chat choice",
        "the run then starts in this chat.",
    )? {
        Asked::Reply(reply) => {
            crate::decision_judge::parse(&reply, crate::decision_judge::LONG_CHAT_VERDICTS)
        }
        Asked::Missing => None,
    };
    let (verdict, fallback) = match verdict {
        Some(verdict) => (Some(verdict), None),
        None => match fallback_judge {
            Some(fallback) => {
                let verdict = match fallback.ask(
                    &crate::decision_judge::long_chat_packet(request, has_context, true),
                    crate::session_title::LONG_CHAT_FALLBACK,
                    "The cheap fallback long-chat choice",
                    "the run then starts in this chat.",
                )? {
                    Asked::Reply(reply) => crate::decision_judge::parse(
                        &reply,
                        crate::decision_judge::LONG_CHAT_VERDICTS,
                    ),
                    Asked::Missing => None,
                };
                let ok = verdict.is_some();
                (verdict, Some(ok))
            }
            None => (None, None),
        },
    };
    let fresh = verdict
        .as_ref()
        .is_some_and(|verdict| verdict.verdict == "fresh");
    let (reason, fallback) = match &verdict {
        Some(verdict) if fresh => (verdict.reason.clone(), fallback),
        Some(verdict) if fallback == Some(true) => (
            format!(
                "The first judge gave no usable answer. The cheap fallback judge chose this chat: {}",
                verdict.reason
            ),
            Some(true),
        ),
        Some(verdict) => (verdict.reason.clone(), None),
        None if fallback == Some(false) => (
            "Both the judge and the cheap fallback judge gave no usable answer, so the run starts in this chat.".into(),
            Some(false),
        ),
        None => (
            "The judge gave no usable answer, so the run starts in this chat.".into(),
            None,
        ),
    };
    let starts = here(reason, fallback);
    let saved = mark(
        &path,
        request,
        if fresh { "fresh" } else { "here" },
        &starts,
    );
    if fresh && saved {
        return Err(Refusal::new(
            CODE,
            format!(
                "This chat already holds about {tokens} tokens. {} chose a fresh session: {}",
                if fallback == Some(true) {
                    "The cheap fallback judge"
                } else {
                    "The judge"
                },
                starts.reason
            ),
            "Do not ask the owner. Write a short summary of what this chat agreed. Then call start again with the same request, the summary as `context`, and `longChat` set to `fresh-session`. \
             adlc-next saves them for the fresh session and opens no run here. Follow its reply.",
        ));
    }
    Ok(Some(starts))
}

/// The saved outcome when the judge chose this chat, so a later successful `start` records
/// the event after a refused start discarded its first run folder.
fn recorded_here(path: &Path) -> Option<StartsHere> {
    let value: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if value["verdict"] != "here" {
        return None;
    }
    Some(StartsHere {
        tokens: value["tokens"].as_u64()?,
        reason: value["reason"].as_str()?.to_owned(),
        fallback: value["fallback"].as_bool(),
    })
}

/// Saves the marker of a choice with the request of `start` and the verdict. Returns whether
/// it was saved.
fn mark(path: &Path, request: Option<&str>, verdict: &str, starts: &StartsHere) -> bool {
    path.parent()
        .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
        && adlc_evidence::write_atomic(
            path,
            serde_json::json!({
                "request": request,
                "verdict": verdict,
                "tokens": starts.tokens,
                "reason": starts.reason,
                "fallback": starts.fallback,
            })
            .to_string()
            .as_bytes(),
        )
        .is_ok()
}

/// What the marker of `session` says about a `fresh` choice: `None` when the core did not
/// choose a fresh session in this session, `Some(None)` when the refused start had no request
/// or an older core asked, and `Some(Some(request))` for the request of the refused start.
pub(crate) fn asked_request(common_dir: &Path, session: &str) -> Option<Option<String>> {
    let bytes = std::fs::read(marker(common_dir, session)).ok()?;
    let value = serde_json::from_slice::<Value>(&bytes).ok();
    if value
        .as_ref()
        .is_some_and(|value| value["verdict"] == "here")
    {
        return None;
    }
    Some(value.and_then(|value| value["request"].as_str().map(str::to_owned)))
}
