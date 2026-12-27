//! One-use proof that a completed prompt came through the adapter.
use crate::{git::Repo, refusal::Refusal, state};
use serde_json::{Value, json};
use std::io;

const FILE: &str = "approval-forward.json";
const LEADER_FORM: &str = "leader-form-forward.json";
const LEADER_FORM_SCHEMA: &str = "adlc.leader-form/1";
pub(crate) const REFUSAL: &str = "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation with the appropriate `confirm` kind: `stop`, `setting`, `archive`, `skip-team-review`, or `resume-run`.";

// Unix reads 32 bytes from the OS. On other platforms, current std RandomState
// uses SipHash-1-3 with 128-bit OS-seeded keys (cached per thread and varied
// per state). Hashing several outputs mixes values unpredictable without those
// keys. The standard library does not promise this algorithm or a CSPRNG API.
pub(crate) fn random() -> io::Result<[u8; 32]> {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut bytes = [0; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(bytes)
    }
    #[cfg(not(unix))]
    {
        Ok(random_fallback())
    }
}

#[cfg(any(not(unix), test))]
fn random_fallback() -> [u8; 32] {
    use sha2::{Digest, Sha256};
    use std::hash::{BuildHasher, Hasher};
    let mut mixed = Sha256::new();
    for index in 0..4 {
        let mut hash = std::collections::hash_map::RandomState::new().build_hasher();
        hash.write_usize(index);
        mixed.update(hash.finish().to_le_bytes());
    }
    mixed.finalize().into()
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
    // The prompt shows no ids: the record binds its nonce to the approval, to the covered
    // digest and to a hash of the issued arguments, so a changed plan or a changed question
    // cannot take an answer to the old prompt.
    let target = crate::remote_run::target_worktree(repo, &st)?;
    let digest = crate::planning::covered_plan(&target.top, run)
        .map_err(|error| io_error(error.message))?
        .hash();
    if format!("approval-{}", &digest[7..19]) != id {
        return Err(io_error("approval changed"));
    }
    let args = &reply["approvalPrompt"]["args"];
    state::save_json_atomic(
        &dir,
        FILE,
        &json!({
            "question": id,
            "digest": digest,
            "hash": hash,
            "args": args_hash(args),
            "prompt": reply["approvalPrompt"]["id"],
        }),
    )
    .map_err(io_error)
}

/// The hash of the arguments of an approval prompt. Object keys are sorted, so the same
/// arguments always give the same hash.
fn args_hash(args: &Value) -> String {
    adlc_evidence::sha256(args.to_string().as_bytes())
}

/// Whether `input` is the prompt that the stored record was issued for. `None` when the
/// record is missing, unreadable or holds no arguments hash.
pub(crate) fn shows(dir: &std::path::Path, input: &Value) -> Option<bool> {
    let record: Value = serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()?;
    let stored = record["args"].as_str()?;
    Some(stored == args_hash(input))
}

/// Whether the stored nonce record was issued for the covered digest `digest`.
pub(crate) fn covers(dir: &std::path::Path, digest: &str) -> bool {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|record| record["digest"] == digest)
}

/// Drop proof when its question closes, so reopening the same id cannot revive it.
/// The caller holds the run lock when saving a production run state.
pub(crate) fn invalidate_closed(dir: &std::path::Path, st: &state::RunState) {
    let path = dir.join(FILE);
    let question = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|record| record["question"].as_str().map(str::to_owned));
    if st.status != state::RunStatus::Open
        || st.eval
        || !question.is_some_and(|id| st.questions.iter().any(|q| q.id == id))
    {
        // A broken proof must not prevent unrelated state updates.
        let _ = std::fs::remove_file(path);
    }
}

fn matches_approval(dir: &std::path::Path, question: &str, request: &Value) -> bool {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|record| {
            record["question"] == question && matches(record["hash"].as_str(), request)
        })
}

pub(crate) fn check_approval(
    repo: &Repo,
    run: &str,
    question: &str,
    request: &Value,
) -> Result<bool, Refusal> {
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    let st = state::load(&repo.common_dir, run)?;
    Ok(st.status == state::RunStatus::Open
        && st.questions.iter().any(|q| q.id == question)
        && matches_approval(&dir, question, request))
}

/// The caller holds the run lock, through the subsequent signature.
pub(crate) fn consume_approval_locked(
    dir: &std::path::Path,
    question: &str,
    request: &Value,
) -> Result<bool, Refusal> {
    if !matches_approval(dir, question, request) {
        return Ok(false);
    }
    std::fs::remove_file(dir.join(FILE)).map_err(io_error)?;
    state::sync_dir(dir);
    Ok(true)
}

/// The stored nonce hash for `question` when `request` forwards its nonce, without consuming
/// it. A typed chat approval keeps this hash until the judge's reply arrives at `done`.
pub(crate) fn approval_hash(
    dir: &std::path::Path,
    question: &str,
    request: &Value,
) -> Option<String> {
    let record: Value = serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()?;
    (record["question"] == question && matches(record["hash"].as_str(), request))
        .then(|| record["hash"].as_str().map(str::to_owned))
        .flatten()
}

/// Whether the current approval prompt of the run matches the nonces in `request`.
pub(crate) fn approval_nonce(dir: &std::path::Path, request: &Value) -> bool {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|record| matches(record["hash"].as_str(), request))
}

/// Whether the stored record is still the one for `question` with nonce hash `hash`: no later
/// prompt replaced it and no answer consumed it.
pub(crate) fn holds(dir: &std::path::Path, question: &str, hash: &str) -> bool {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|record| record["question"] == question && record["hash"] == hash)
}

/// Consume the record that [`holds`] names. The caller holds the run lock, through the
/// subsequent signature.
pub(crate) fn consume_hash_locked(
    dir: &std::path::Path,
    question: &str,
    hash: &str,
) -> Result<bool, Refusal> {
    if !holds(dir, question, hash) {
        return Ok(false);
    }
    std::fs::remove_file(dir.join(FILE)).map_err(io_error)?;
    state::sync_dir(dir);
    Ok(true)
}

/// The hash of the arguments of a leader question form.
pub(crate) fn args_digest(args: &Value) -> String {
    args_hash(args)
}

/// Issues the nonce for a leader chat's question form from a status reply. The record binds
/// the nonce to the session, the holder, the run, the question ids and the arguments.
pub(crate) fn issue_leader_form(
    repo: &Repo,
    reply: &Value,
    session: &str,
    hash: &str,
) -> Result<(), Refusal> {
    let run = reply["run"]
        .as_str()
        .filter(|run| crate::ids::is_ticket_id(run))
        .ok_or_else(|| io_error("missing run"))?;
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = state::lock(&dir)?;
    let st = state::load(&repo.common_dir, run)?;
    let leader = state::leader_checked(&repo.common_dir, &st.session)
        .ok()
        .flatten();
    if st.status != state::RunStatus::Open
        || st.waiting_for != state::WaitingFor::Owner
        || leader.as_deref() != Some(session)
        || !crate::remote_run::top_level(repo, session)
    {
        return Err(io_error("leader wait changed"));
    }
    let args = &reply["questionPrompt"]["args"];
    let questions: Vec<String> = args["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|question| question["header"].as_str().map(str::to_owned))
        .collect();
    if questions.is_empty()
        || !questions
            .iter()
            .all(|id| st.questions.iter().any(|q| &q.id == id))
    {
        return Err(io_error("question prompt changed"));
    }
    let record = json!({
        "schema": LEADER_FORM_SCHEMA,
        "session": session,
        "holder": st.session,
        "run": run,
        "questions": questions,
        "args": args_hash(args),
        "hash": hash,
    });
    state::save_json_atomic(&dir, LEADER_FORM, &record).map_err(io_error)
}

/// The current leader question-form record of a run, with its schema checked.
pub(crate) fn leader_form(dir: &std::path::Path) -> Option<Value> {
    let record: Value = serde_json::from_slice(&std::fs::read(dir.join(LEADER_FORM)).ok()?).ok()?;
    (record["schema"] == LEADER_FORM_SCHEMA).then_some(record)
}

/// Whether the completed form request carries the nonce that issued `record`.
pub(crate) fn leader_form_nonce(record: &Value, request: &Value) -> bool {
    matches(record["hash"].as_str(), request)
}

/// Removes the leader question-form record when its hash is `hash`. The caller holds the run
/// lock.
pub(crate) fn consume_leader_form_locked(
    dir: &std::path::Path,
    hash: &str,
) -> Result<bool, Refusal> {
    if leader_form(dir).is_none_or(|record| record["hash"].as_str() != Some(hash)) {
        return Ok(false);
    }
    std::fs::remove_file(dir.join(LEADER_FORM)).map_err(io_error)?;
    state::sync_dir(dir);
    Ok(true)
}

/// Drops the leader question-form record when a bound question closed or the holder changed.
pub(crate) fn invalidate_leader_form(dir: &std::path::Path, st: &state::RunState) {
    let Some(record) = leader_form(dir) else {
        return;
    };
    let open = st.status == state::RunStatus::Open
        && record["holder"].as_str() == Some(st.session.as_str())
        && record["questions"].as_array().is_some_and(|ids| {
            ids.iter().all(|id| {
                id.as_str()
                    .is_some_and(|id| st.questions.iter().any(|q| q.id.as_str() == id))
            })
        });
    if !open {
        let _ = std::fs::remove_file(dir.join(LEADER_FORM));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_mixes_os_keyed_hashes_into_distinct_32_byte_values() {
        let values: std::collections::HashSet<_> = (0..256).map(|_| random_fallback()).collect();
        assert_eq!(values.len(), 256);
    }

    #[test]
    fn generated_nonces_are_distinct_and_encoded_as_32_bytes() {
        let nonces: std::collections::HashSet<_> = (0..256)
            .map(|_| {
                let (nonce, _) = create().unwrap();
                assert_eq!(nonce.len(), 64);
                assert!(
                    nonce
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                );
                nonce
            })
            .collect();
        assert_eq!(nonces.len(), 256);
    }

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
