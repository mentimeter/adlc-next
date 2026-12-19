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

/// The file that shows that the core asked in `session`.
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
        && adlc_evidence::write_atomic(&path, b"asked\n").is_ok();
    if !saved {
        return Ok(());
    }
    Err(Refusal::new(
        CODE,
        format!(
            "This chat already holds about {tokens} tokens. Every later call of the run rereads them, so the run costs more here than in a fresh session."
        ),
        "Ask the owner one question, and do not choose for the owner: start the run in a fresh session, or continue here? \
         If the owner chooses a fresh session, write a short summary of what this chat agreed. Then give the owner these steps: \
         1. Open a new session in this checkout. 2. Paste the summary as the first message. 3. Send the same /adlc-next request. \
         The agent there passes the summary as the `context` of start. Do not call start here. \
         If the owner chooses to continue here, call start again with the same request and context. adlc-next does not ask again in this session.",
    ))
}
