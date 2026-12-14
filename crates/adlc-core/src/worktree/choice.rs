//! The one question before a request moves (contract 7.1, "The question").
//!
//! The `command` operation saves the question for the session. The owner's answer comes back
//! through `answer`, and the core then moves the request or starts it here.

use super::{Choice, Work};
use crate::git::Repo;
use crate::refusal::Refusal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Every question id starts with this.
pub const PREFIX: &str = "worktree-choice-";
pub const THIS_BRANCH: &str = "This branch";
pub const NEW_WORK: &str = "New work";
pub const HERE: &str = "Here";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    id: String,
    session: String,
    choice: Choice,
    request: String,
    branch: String,
    head: String,
}

/// The owner's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Start the request where the session is.
    Here,
    /// Move the request.
    Move(Work),
}

fn file(common_dir: &Path, session: &str) -> PathBuf {
    common_dir
        .join("adlc-next")
        .join("worktree-choice")
        .join(format!(
            "{}.json",
            adlc_evidence::lower_hex(&Sha256::digest(session.as_bytes()))
        ))
}

fn io_error(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "worktree-choice-io",
        format!("Cannot read or save the question about where the request runs: {error}."),
        "Check the shared git folder, then ask the owner to send /adlc-next with the request again.",
    )
}

fn question_text(choice: Choice, branch: &str) -> String {
    match choice {
        Choice::HereOrNew => "Run this request here, or as new work in its own worktree?".into(),
        Choice::BranchOrNew => {
            format!("Is this request for the branch {branch}, or is it new work?")
        }
    }
}

fn options(choice: Choice) -> [&'static str; 2] {
    match choice {
        Choice::HereOrNew => [HERE, NEW_WORK],
        Choice::BranchOrNew => [THIS_BRANCH, NEW_WORK],
    }
}

/// Saves the question for this session, replacing an older one, and returns the reply.
pub fn ask(repo: &Repo, session: &str, choice: Choice, request: &str) -> Result<Value, Refusal> {
    let branch = repo
        .branch
        .clone()
        .ok_or_else(|| io_error("HEAD is detached"))?;
    let head = head(&repo.top).ok_or_else(|| io_error("cannot read HEAD"))?;
    let id = format!("{PREFIX}{}", crate::forward::create().map_err(io_error)?.0);
    let pending = Pending {
        id: id.clone(),
        session: session.into(),
        choice,
        request: request.into(),
        branch: branch.clone(),
        head,
    };
    let path = file(&repo.common_dir, session);
    let dir = path.parent().expect("a folder");
    std::fs::create_dir_all(dir).map_err(io_error)?;
    adlc_evidence::write_atomic(&path, &serde_json::to_vec(&pending).expect("serializable"))
        .map_err(io_error)?;
    let explain = match choice {
        Choice::HereOrNew => format!(
            "{HERE}: the run starts in this checkout. {NEW_WORK}: adlc-next prepares a worktree from the latest origin default branch, and the owner continues there."
        ),
        Choice::BranchOrNew => format!(
            "{THIS_BRANCH}: adlc-next moves {branch} and its uncommitted changes to a worktree of their own. {NEW_WORK}: adlc-next prepares a worktree from the latest origin default branch. In both cases the owner continues there."
        ),
    };
    let [first, second] = options(choice);
    Ok(json!({
        "ok": true,
        "text": format!(
            "Do not call start yet. Ask the owner this one question word for word, with the options {first} and {second}, and do not choose for the owner. {explain} After asking, end your turn. Then call adlc_next with action answer, question {id}, and the option text as text."
        ),
        "waitingFor": "owner",
        "questions": [{
            "id": id,
            "text": question_text(choice, &branch),
            "options": options(choice),
        }],
        "request": request,
    }))
}

/// Removes this session's question, if any.
pub fn clear(repo: &Repo, session: &str) {
    let _ = std::fs::remove_file(file(&repo.common_dir, session));
}

/// True when this session has a question that waits for the owner.
pub fn pending(repo: &Repo, session: &str) -> bool {
    file(&repo.common_dir, session).is_file()
}

/// The refusal for a start while the question waits.
pub fn pending_refusal() -> Refusal {
    Refusal::new(
        "worktree-choice-pending",
        "This session has a question about where the request runs, and the owner has not answered it.",
        "Ask the owner the question from the /adlc-next reply, then call answer with its id and the owner's option. Or the owner sends /adlc-next with the request again.",
    )
}

/// Reads and removes the answered question. Returns the answer and the saved request.
pub fn take(
    repo: &Repo,
    session: &str,
    obj: &Map<String, Value>,
) -> Result<(Answer, String), Refusal> {
    let id = obj
        .get("question")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let again = "Ask the owner to send /adlc-next with the request again.";
    let path = file(&repo.common_dir, session);
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Refusal::new(
                "worktree-choice-missing",
                format!("No question {id} waits in this session."),
                again,
            ));
        }
        Err(error) => return Err(io_error(error)),
    };
    let pending: Pending = serde_json::from_slice(&text).map_err(|error| {
        clear(repo, session);
        io_error(error)
    })?;
    if pending.id != id || pending.session != session {
        return Err(Refusal::new(
            "worktree-choice-missing",
            format!("No question {id} waits in this session."),
            format!("Use question {}, or: {again}", pending.id),
        ));
    }
    let reply = obj
        .get("text")
        .or_else(|| obj.get("reply"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let word = reply
        .trim()
        .trim_end_matches('.')
        .trim()
        .to_ascii_lowercase();
    if word.is_empty() {
        return Err(Refusal::new(
            "not-an-answer",
            "The answer is empty.",
            "Pass the owner's option as text.",
        ));
    }
    let answer = match (pending.choice, word.as_str()) {
        (Choice::HereOrNew, "here") => Answer::Here,
        (Choice::BranchOrNew, "this branch" | "branch") => Answer::Move(Work::ThisBranch),
        (_, "new work" | "new") => Answer::Move(Work::New),
        _ => {
            let [first, second] = options(pending.choice);
            return Err(Refusal::new(
                "unclear-answer",
                format!("`{reply}` is not one of the options."),
                format!("Ask the owner to pick {first} or {second}, then answer with that option."),
            ));
        }
    };
    // The answer holds only for the branch and commit the owner saw.
    if repo.branch.as_deref() != Some(pending.branch.as_str())
        || head(&repo.top).as_deref() != Some(pending.head.as_str())
    {
        clear(repo, session);
        return Err(Refusal::new(
            "worktree-choice-stale",
            "The branch or its commit changed after the question was asked.",
            again,
        ));
    }
    clear(repo, session);
    Ok((answer, pending.request))
}

/// Inside a request, a found commit is kept for the rest of the read phase
/// ([`adlc_evidence::reuse_ref`]). No answer is read again.
fn head(top: &Path) -> Option<String> {
    adlc_evidence::reuse_ref(top, "HEAD^{commit}", || {
        super::read(top, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .map(Some)
            .ok_or(())
    })
    .ok()
    .flatten()
}
