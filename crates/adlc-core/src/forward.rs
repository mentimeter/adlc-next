//! One-use proof that a completed prompt came through the adapter.
use crate::{git::Repo, refusal::Refusal, state};
use serde_json::{Value, json};
use std::io;

const FILE: &str = "approval-forward.json";
pub(crate) const REFUSAL: &str =
    "Nothing was signed or confirmed. Call adlc_next with action next for the current request.";

// On Unix the OS supplies 32 random bytes. Elsewhere, mix outputs of the
// standard library's randomly keyed hashers with a counter and the clock.
fn random() -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    #[cfg(unix)]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    }
    #[cfg(not(unix))]
    {
        use std::hash::{BuildHasher, Hasher};
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        for (index, chunk) in bytes.chunks_exact_mut(8).enumerate() {
            let mut hash = std::collections::hash_map::RandomState::new().build_hasher();
            hash.write_u128(now);
            hash.write_u64(count);
            hash.write_usize(index);
            hash.write_u32(std::process::id());
            chunk.copy_from_slice(&hash.finish().to_le_bytes());
        }
    }
    Ok(bytes)
}

pub(crate) fn create() -> io::Result<(String, String)> {
    let bytes = random()?;
    let nonce = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok((nonce, adlc_evidence::sha256(&bytes)))
}

pub(crate) fn matches(hash: Option<&str>, request: &Value) -> bool {
    let Some(hash) = hash else {
        return false;
    };
    request["nonces"].as_array().is_some_and(|nonces| {
        nonces.iter().any(|nonce| {
            let Some(nonce) = nonce
                .as_str()
                .filter(|value| value.len() == 64 && value.is_ascii())
            else {
                return false;
            };
            let mut bytes = [0; 32];
            for (index, byte) in bytes.iter_mut().enumerate() {
                let Ok(value) = u8::from_str_radix(&nonce[index * 2..index * 2 + 2], 16) else {
                    return false;
                };
                *byte = value;
            }
            adlc_evidence::sha256(&bytes) == hash
        })
    })
}

fn io_error(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "forward-io",
        format!("Cannot protect the prompt: {error}."),
        "Call adlc_next with action next to retry.",
    )
}

pub(crate) fn issue_approval(repo: &Repo, reply: &Value, hash: &str) -> Result<(), Refusal> {
    let run = reply["run"]
        .as_str()
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| io_error("missing run"))?;
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    let st = state::load(&repo.common_dir, run)?;
    let id = st
        .questions
        .iter()
        .find(|question| question.id.starts_with("approval-"))
        .map(|question| question.id.as_str())
        .ok_or_else(|| io_error("approval is no longer open"))?;
    if st.status != state::RunStatus::Open
        || !reply["questions"]
            .as_array()
            .is_some_and(|questions| questions.iter().any(|question| question["id"] == id))
    {
        return Err(io_error("approval changed"));
    }
    state::save_json_atomic(&dir, FILE, &json!({"question":id,"hash":hash})).map_err(io_error)
}

/// Drop proof when its question closes, so reopening the same id cannot revive it.
/// The caller holds the run lock when saving a production run state.
pub(crate) fn invalidate_closed(dir: &std::path::Path, st: &state::RunState) -> io::Result<()> {
    let path = dir.join(FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let question = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|record| record["question"].as_str().map(str::to_owned));
    if st.status != state::RunStatus::Open
        || st.eval
        || !question.is_some_and(|id| st.questions.iter().any(|q| q.id == id))
    {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

pub(crate) fn consume_approval(
    repo: &Repo,
    run: &str,
    question: &str,
    request: &Value,
) -> Result<bool, Refusal> {
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    let st = state::load(&repo.common_dir, run)?;
    if st.status != state::RunStatus::Open || !st.questions.iter().any(|q| q.id == question) {
        return Ok(false);
    }
    let path = dir.join(FILE);
    let record: Value = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io_error)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(io_error(error)),
    };
    if record["question"] != question || !matches(record["hash"].as_str(), request) {
        return Ok(false);
    }
    std::fs::remove_file(path).map_err(io_error)?;
    state::sync_dir(&dir);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonce_hash_matches_only_a_forwarded_32_byte_value() {
        let (first, hash) = create().unwrap();
        let (second, _) = create().unwrap();
        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
        assert!(!matches(Some(&hash), &json!({})));
        assert!(!matches(Some(&hash), &json!({"nonces":[second, "bad"]})));
        assert!(!matches(None, &json!({"nonces":[first]})));
        assert!(matches(Some(&hash), &json!({"nonces":["bad", first]})));
    }
}
