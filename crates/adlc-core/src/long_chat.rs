//! The question before a run starts in a long chat (contract §7.2, "A long chat at `start`").
//!
//! Each call of the main agent rereads the whole chat. A run that starts in a chat with a long
//! history pays for that history on every later call. The adapter sends the size of the chat at
//! `start`. At or above [`LONG_CHAT_TOKENS`], the first `start` of the session refuses, so the
//! agent can ask the owner to start in a fresh session. The refusal marks the session. A repeated
//! `start` in the same session does not ask again.

use crate::refusal::Refusal;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The `start` field: the tokens of the main chat when the run starts.
pub(crate) const FIELD: &str = "contextTokens";

/// The chat size from which `start` asks for a fresh session.
pub(crate) const LONG_CHAT_TOKENS: u64 = 60_000;

/// The refusal code.
pub(crate) const CODE: &str = "long-chat";

/// The size that the adapter sent. An absent or invalid value is unknown.
fn tokens(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64)
}

/// The file that shows that the core asked in `session`. It holds the request of the refused
/// `start`, so a fresh session starts from the owner's words (see [`asked_request`]).
fn marker(common_dir: &Path, session: &str) -> PathBuf {
    common_dir
        .join("adlc-next")
        .join("long-chat")
        .join(adlc_evidence::lower_hex(&Sha256::digest(
            session.as_bytes(),
        )))
}

/// Refuses the first `start` of a long chat in `session`. Every other case passes. A marker
/// that cannot be written lets the start pass, so the question never repeats without end.
pub(crate) fn check(
    common_dir: &Path,
    session: &str,
    value: Option<&Value>,
    request: Option<&str>,
) -> Result<(), Refusal> {
    let Some(tokens) = tokens(value).filter(|tokens| *tokens >= LONG_CHAT_TOKENS) else {
        return Ok(());
    };
    let path = marker(common_dir, session);
    if path.exists() {
        return Ok(());
    }
    let saved = path
        .parent()
        .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
        && adlc_evidence::write_atomic(
            &path,
            serde_json::json!({"request": request})
                .to_string()
                .as_bytes(),
        )
        .is_ok();
    if !saved {
        return Ok(());
    }
    Err(Refusal::new(
        CODE,
        format!(
            "This chat already holds about {tokens} tokens. Every later call of the run rereads them, so the run costs more here than in a fresh session."
        ),
        "Ask the owner one question, and do not choose for the owner: start the run in a fresh session, or continue here? \
         If the owner chooses a fresh session, write a short summary of what this chat agreed. Then call start again with the same request, the summary as `context`, and `longChat` set to `fresh-session`. \
         adlc-next saves them for the fresh session and opens no run here. Follow its reply. \
         If the owner chooses to continue here, call start again with the same request and context. adlc-next does not ask again in this session.",
    ))
}

/// What the marker of `session` says about the refused `start`: `None` when the core did not
/// ask in this session, `Some(None)` when the refused start had no request or an older core
/// asked, and `Some(Some(request))` for the request of the refused start.
pub(crate) fn asked_request(common_dir: &Path, session: &str) -> Option<Option<String>> {
    let bytes = std::fs::read(marker(common_dir, session)).ok()?;
    Some(
        serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|value| value["request"].as_str().map(str::to_owned)),
    )
}
