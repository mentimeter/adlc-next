//! The one question before a request moves (contract 7.1, "The question").
//!
//! The `command` operation saves the question for the session. The owner's answer comes back
//! through `answer`, and ADLC then moves the request or starts it here.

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
pub const CONTINUE_PR: &str = "Continue PR";
pub const RETRY_PR: &str = "Retry PR";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    id: String,
    session: String,
    choice: Choice,
    request: String,
    branch: Option<String>,
    head: Option<String>,
    /// The start request reported that the adapter has the `questions` capability.
    #[serde(default)]
    questions: bool,
}

#[derive(Serialize, Deserialize)]
struct PrApproval {
    request: String,
    branch: String,
    head: String,
    claimed: u64,
}

fn approval_file(common_dir: &Path, key: &str) -> PathBuf {
    file(common_dir, key).with_extension("pr-approval")
}

fn target_key(path: &Path) -> String {
    format!("target:{}", path.display())
}

/// A closed-PR answer applies only to this session, request and exact PR head.
pub(super) fn approve_pr(
    repo: &Repo,
    session: &str,
    request: &str,
    branch: &str,
    head: &str,
    now: u64,
    target: Option<&Path>,
) -> Result<(), Refusal> {
    let path = approval_file(&repo.common_dir, session);
    std::fs::create_dir_all(path.parent().expect("a folder")).map_err(io_error)?;
    let approval = PrApproval {
        request: request.into(),
        branch: branch.into(),
        head: head.into(),
        claimed: now,
    };
    let bytes = serde_json::to_vec(&approval).expect("serializable");
    adlc_evidence::write_atomic(&path, &bytes).map_err(io_error)?;
    if let Some(target) = target {
        adlc_evidence::write_atomic(
            &approval_file(&repo.common_dir, &target_key(target)),
            &bytes,
        )
        .map_err(io_error)?;
    }
    Ok(())
}

pub(super) fn approved_pr(
    repo: &Repo,
    session: &str,
    request: &str,
    branch: &str,
    head: &str,
    now: u64,
) -> bool {
    let valid = |key: &str| {
        std::fs::read(approval_file(&repo.common_dir, key))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<PrApproval>(&bytes).ok())
            .is_some_and(|approval| {
                approval.request == request
                    && approval.branch == branch
                    && approval.head == head
                    && now >= approval.claimed
                    && now - approval.claimed < super::HOLD.as_secs()
            })
    };
    valid(session)
        || (repo.branch.as_deref() == Some(branch)
            && super::carried(repo, request)
            && valid(&target_key(&repo.top)))
}

/// The owner's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Start the request where the session is.
    Here,
    /// Move the request.
    Move(Work),
    /// Re-read the PR and continue its branch, including a closed PR if the owner chose it.
    ContinuePr { allow_closed: bool },
    /// Ask for a separate new-work request instead of reusing the PR request.
    DescribeNewWork,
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

fn question_text(choice: &Choice, branch: &str) -> String {
    match choice {
        Choice::HereOrNew => "Run this request here, or as new work in its own worktree?".into(),
        Choice::BranchOrNew => {
            format!("Is this request for the branch {branch}, or is it new work?")
        }
        Choice::ClosedPr => {
            "This pull request is closed. Continue its branch, or describe new work?".into()
        }
        Choice::UnreadablePr(why) => {
            format!("The pull request could not be read: {why}. Retry it, or describe new work?")
        }
    }
}

fn options(choice: &Choice) -> [&'static str; 2] {
    match choice {
        Choice::HereOrNew => [HERE, NEW_WORK],
        Choice::BranchOrNew => [THIS_BRANCH, NEW_WORK],
        Choice::ClosedPr => [CONTINUE_PR, NEW_WORK],
        Choice::UnreadablePr(_) => [RETRY_PR, NEW_WORK],
    }
}

/// The reply that asks the question of `pending`.
fn reply(pending: &Pending) -> Value {
    let id = &pending.id;
    let branch_name = pending.branch.as_deref().unwrap_or("detached HEAD");
    let choice = &pending.choice;
    let question = crate::state::Question {
        id: id.clone(),
        text: question_text(choice, branch_name),
        options: options(choice).into_iter().map(str::to_owned).collect(),
        ..Default::default()
    };
    let explain = match choice {
        Choice::HereOrNew => format!(
            "{HERE}: the run starts in this checkout. {NEW_WORK}: adlc-next prepares a worktree from the latest origin default branch, and the owner continues there."
        ),
        Choice::BranchOrNew => format!(
            "{THIS_BRANCH}: adlc-next moves {branch_name} and its uncommitted changes to a worktree of their own. {NEW_WORK}: adlc-next prepares a worktree from the latest origin default branch. In both cases the owner continues there."
        ),
        Choice::ClosedPr => format!(
            "{CONTINUE_PR}: recheck the pull request and continue its head branch. {NEW_WORK}: ask for a separate request that describes the new work."
        ),
        Choice::UnreadablePr(_) => format!(
            "{RETRY_PR}: try to read the pull request again. {NEW_WORK}: ask for a separate request that describes the new work."
        ),
    };
    let [first, second] = options(choice);
    let prompt = crate::engine::pre_run_question_prompt(pending.questions, &question);
    let text = if prompt.is_some() {
        format!(
            "Do not call start yet. Call the question tool with questionPrompt.args exactly, with the options {first} and {second}, and do not choose for the owner. {explain} Then call adlc_next with action answer, question {id}, with the option they pick in text and the owner's own words in reply. If the owner dismisses the form or replies in chat instead, ask the question in chat and submit that same answer."
        )
    } else {
        format!(
            "Do not call start yet. Ask the owner this one question word for word, with the options {first} and {second}, and do not choose for the owner. {explain} After asking, end your turn. Then call adlc_next with action answer, question {id}, and the option text as text."
        )
    };
    let mut reply = json!({
        "ok": true,
        "text": text,
        "waitingFor": "owner",
        "questions": [{
            "id": id,
            "text": question_text(choice, branch_name),
            "options": options(choice),
        }],
        "request": pending.request,
    });
    if let Some(prompt) = prompt {
        reply["questionPrompt"] = prompt;
    }
    reply
}

/// Saves the question for this session, replacing an older one, and returns the reply.
pub fn ask(repo: &Repo, session: &str, choice: Choice, request: &str) -> Result<Value, Refusal> {
    ask_with_prompt(repo, session, choice, request, false)
}

/// [`ask`], with `questions` saying whether the start request reported the `questions`
/// capability so the reply can carry `questionPrompt`.
pub fn ask_with_prompt(
    repo: &Repo,
    session: &str,
    choice: Choice,
    request: &str,
    questions: bool,
) -> Result<Value, Refusal> {
    let branch = repo.branch.clone();
    if branch.is_none() && matches!(choice, Choice::HereOrNew | Choice::BranchOrNew) {
        return Err(io_error("HEAD is detached"));
    }
    let head = head_or_unborn(repo)?;
    if head.is_none() && matches!(choice, Choice::HereOrNew | Choice::BranchOrNew) {
        return Err(io_error("cannot read HEAD"));
    }
    let id = format!("{PREFIX}{}", crate::forward::create().map_err(io_error)?.0);
    let pending = Pending {
        id,
        session: session.into(),
        choice,
        request: request.into(),
        branch,
        head,
        questions,
    };
    let path = file(&repo.common_dir, session);
    let dir = path.parent().expect("a folder");
    std::fs::create_dir_all(dir).map_err(io_error)?;
    adlc_evidence::write_atomic(&path, &serde_json::to_vec(&pending).expect("serializable"))
        .map_err(io_error)?;
    Ok(reply(&pending))
}

/// The question again, for `next` while it waits.
pub fn peek(repo: &Repo, session: &str) -> Option<Value> {
    let pending: Pending =
        serde_json::from_slice(&std::fs::read(file(&repo.common_dir, session)).ok()?).ok()?;
    (pending.session == session).then(|| reply(&pending))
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
    let answer = match (&pending.choice, word.as_str()) {
        (Choice::HereOrNew, "here") => Answer::Here,
        (Choice::BranchOrNew, "this branch" | "branch") => Answer::Move(Work::ThisBranch),
        (Choice::ClosedPr, "continue pr" | "continue") => Answer::ContinuePr { allow_closed: true },
        (Choice::UnreadablePr(_), "retry pr" | "retry") => Answer::ContinuePr {
            allow_closed: false,
        },
        (Choice::ClosedPr | Choice::UnreadablePr(_), "new work" | "new") => Answer::DescribeNewWork,
        (_, "new work" | "new") => Answer::Move(Work::New),
        _ => {
            let [first, second] = options(&pending.choice);
            return Err(Refusal::new(
                "unclear-answer",
                format!("`{reply}` is not one of the options."),
                format!("Ask the owner to pick {first} or {second}, then answer with that option."),
            ));
        }
    };
    // The answer holds only for the branch and commit the owner saw.
    if repo.branch != pending.branch || head_or_unborn(repo)? != pending.head {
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

/// A missing HEAD is safe to record only when it is an unborn branch, not a read failure.
fn head_or_unborn(repo: &Repo) -> Result<Option<String>, Refusal> {
    if let Some(head) = head(&repo.top) {
        return Ok(Some(head));
    }
    let branch = repo
        .branch
        .as_deref()
        .ok_or_else(|| io_error("cannot read HEAD"))?;
    let reference = format!("refs/heads/{branch}");
    let symbolic =
        crate::retroactive::local::output(&repo.top, &["symbolic-ref", "--quiet", "HEAD"])
            .map_err(|_| io_error("cannot read HEAD"))?;
    if !symbolic.status.success()
        || std::str::from_utf8(&symbolic.stdout).ok().map(str::trim) != Some(reference.as_str())
    {
        return Err(io_error("cannot read HEAD"));
    }
    let exists = crate::retroactive::local::output(
        &repo.top,
        &["show-ref", "--verify", "--quiet", &reference],
    )
    .map_err(|_| io_error("cannot read HEAD"))?;
    if exists.status.code() == Some(1) {
        Ok(None)
    } else {
        Err(io_error("cannot read HEAD"))
    }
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
