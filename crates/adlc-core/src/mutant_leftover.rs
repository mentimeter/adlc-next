//! A mutant that a stopped or interrupted mutation step left in a source file.
//!
//! The mutation step journals each mutant in `<run dir>/mutation/restore.json` and keeps the
//! original bytes in `restore.bin`. `done`, `stop`, `status` and `next` read that journal, so no
//! command leaves a mutated file behind in silence. Recovery follows the mutator's rules and never
//! overwrites a later edit.
use crate::{git::Repo, refusal::Refusal, state::RunState};
use adlc_packs::mutation::{self, Leftover, Pending};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// What a journal check found.
enum Found {
    /// The journal names this file and state.
    Journal(Pending),
    /// A journal exists, but the core cannot check it.
    Unchecked { message: String, next: String },
}

/// The working tree of the run's branch, which holds the journaled file.
fn top(repo: &Repo, st: &RunState) -> Option<PathBuf> {
    if repo.branch == st.branch || crate::branch_rename::is_run_branch(repo, st) {
        return Some(repo.top.clone());
    }
    in_worktrees(&crate::dashboard::worktrees(&repo.common_dir), st)
}

fn in_worktrees(worktrees: &[(PathBuf, Option<String>)], st: &RunState) -> Option<PathBuf> {
    let branch = st.branch.as_deref()?;
    worktrees
        .iter()
        .find(|(_, b)| b.as_deref() == Some(branch))
        .map(|(path, _)| path.clone())
}

fn find(top: impl FnOnce() -> Option<PathBuf>, st: &RunState, dir: &Path) -> Option<Found> {
    let journal = dir.join("mutation/restore.json");
    match std::fs::symlink_metadata(&journal) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        _ => {}
    }
    let Some(top) = top() else {
        let branch = st.branch.as_deref().unwrap_or("(detached)");
        return Some(Found::Unchecked {
            message: format!(
                "A mutant journal is left in `{}`, and no worktree has the run's branch `{branch}`.",
                journal.display()
            ),
            next: format!(
                "Check out `{branch}` in a worktree, then run the command again from there."
            ),
        });
    };
    Some(match mutation::leftover(&top, dir) {
        Ok(Some(pending)) => Found::Journal(pending),
        Ok(None) => return None,
        Err(error) => Found::Unchecked {
            message: format!(
                "The mutant journal `{}` cannot be checked: {}",
                journal.display(),
                error.message
            ),
            next: format!(
                "Repair `{}` and `restore.bin` beside it, or restore the journaled file by hand and remove both, then run the command again.",
                journal.display()
            ),
        },
    })
}

fn label(leftover: Leftover) -> &'static str {
    match leftover {
        Leftover::Mutant => "mutant",
        Leftover::Restored => "restored",
        Leftover::Changed => "changed",
        Leftover::BadBackup => "bad-backup",
    }
}

/// Text for a journal that recovery refuses. `again` names the command to repeat.
fn refused(pending: &Pending, dir: &Path, again: &str) -> (String, String) {
    let file = &pending.file;
    let backup = dir.join("mutation/restore.bin");
    let backup = backup.display();
    match pending.leftover {
        Leftover::Changed => (
            format!(
                "`{file}` holds neither its original bytes nor the recorded mutant. It changed after the mutation step wrote a mutant."
            ),
            format!(
                "Save your later edits to `{file}`. Then restore the original from `{backup}`, or put back the recorded mutant, and {again}."
            ),
        ),
        Leftover::BadBackup => (
            format!(
                "The saved original of `{file}` in `{backup}` does not match the journal's originalSha256."
            ),
            format!(
                "Restore a verified copy of the original bytes of `{file}` to `{backup}`, then {again}. Keep `{file}` and restore.json unchanged until recovery succeeds."
            ),
        ),
        Leftover::Mutant | Leftover::Restored => unreachable!("recovery accepts this journal"),
    }
}

/// The `mutantLeftover` field of `status`: present while a mutant journal is left.
pub(crate) fn status(repo: &Repo, st: &RunState, dir: &Path) -> Option<Value> {
    report(|| top(repo, st), st, dir, "call status again")
}

/// The `mutantLeftover` field for a dashboard row. `worktrees` are the repository's worktrees.
pub(crate) fn status_in(
    worktrees: &[(PathBuf, Option<String>)],
    st: &RunState,
    dir: &Path,
) -> Option<Value> {
    report(|| in_worktrees(worktrees, st), st, dir, "call status again")
}

/// The `mutantLeftover` field. `again` names the command to repeat after a manual recovery.
fn report(
    top: impl FnOnce() -> Option<PathBuf>,
    st: &RunState,
    dir: &Path,
    again: &str,
) -> Option<Value> {
    let open = st.status == crate::state::RunStatus::Open;
    match find(top, st, dir)? {
        Found::Unchecked { message, next } => Some(json!({
            "file": null, "state": "unchecked", "message": message, "next": next,
        })),
        Found::Journal(pending) => {
            let file = &pending.file;
            let (message, next) = match pending.leftover {
                // The source is already clean; the next recovery only clears the journal.
                Leftover::Restored => return None,
                Leftover::Mutant => (
                    format!("`{file}` still holds a mutant from the mutation step."),
                    if open {
                        format!("Call done, or run adlc-next stop. Both restore `{file}` first.")
                    } else {
                        format!(
                            "Copy `{}` over `{file}`, then remove restore.json and restore.bin beside it.",
                            dir.join("mutation/restore.bin").display()
                        )
                    },
                ),
                Leftover::Changed | Leftover::BadBackup => refused(&pending, dir, again),
            };
            Some(json!({
                "file": file, "state": label(pending.leftover), "message": message, "next": next,
            }))
        }
    }
}

/// The `mutantLeftover` field of a `next` packet and the text that goes before its instruction.
/// The text tells the agent to leave the journaled file alone.
pub(crate) fn packet(repo: &Repo, st: &RunState, dir: &Path) -> Option<(Value, String)> {
    let leftover = report(|| top(repo, st), st, dir, "call done again")?;
    let file = leftover["file"]
        .as_str()
        .map_or("the journaled file".to_owned(), |file| format!("`{file}`"));
    let text = if leftover["state"] == "mutant" {
        format!(
            "{file} still holds a mutant from the mutation step. Call done before any other work: it restores {file} first. Do not edit, restore, stash or commit {file} yourself."
        )
    } else {
        format!(
            "Tell the owner: {} {} Do not edit, restore, stash or commit {file} yourself.",
            leftover["message"].as_str().unwrap_or_default(),
            leftover["next"].as_str().unwrap_or_default()
        )
    };
    Some((leftover, text))
}

/// The command that recovers, for its refusal text.
#[derive(Clone, Copy)]
enum Verb {
    Done,
    Stop,
}

impl Verb {
    fn prefix(self) -> &'static str {
        match self {
            Self::Done => "done did not check the open step.",
            Self::Stop => "The run was not stopped.",
        }
    }

    fn again(self) -> &'static str {
        match self {
            Self::Done => "call done again",
            Self::Stop => "run adlc-next stop again",
        }
    }
}

fn refusal(verb: Verb, message: String, next: String) -> Refusal {
    Refusal::new(
        "mutant-leftover",
        format!("{} {message}", verb.prefix()),
        next,
    )
    .for_owner()
}

fn check(repo: &Repo, st: &RunState, dir: &Path, verb: Verb) -> Result<(), Refusal> {
    match find(|| top(repo, st), st, dir) {
        None => Ok(()),
        Some(Found::Unchecked { message, next }) => Err(refusal(verb, message, next)),
        Some(Found::Journal(pending)) => match pending.leftover {
            Leftover::Mutant | Leftover::Restored => Ok(()),
            Leftover::Changed | Leftover::BadBackup => {
                let (message, next) = refused(&pending, dir, verb.again());
                Err(refusal(verb, message, next))
            }
        },
    }
}

/// Refuse a stop that would leave a mutant the core cannot restore. Changes no file.
pub(crate) fn check_stop(repo: &Repo, st: &RunState, dir: &Path) -> Result<(), Refusal> {
    check(repo, st, dir, Verb::Stop)
}

/// Restore a leftover mutant before the run stops. Returns the restored file, if any.
/// Refuses, and changes no file, when the source changed after the mutant.
pub(crate) fn recover_for_stop(
    repo: &Repo,
    st: &RunState,
    dir: &Path,
) -> Result<Option<String>, Refusal> {
    recover(repo, st, dir, Verb::Stop)
}

/// Restore a leftover mutant before `done` checks the working tree, whatever the open step.
/// Returns the restored file, if any. Refuses, and changes no file, when the source changed
/// after the mutant.
pub(crate) fn recover_for_done(
    repo: &Repo,
    st: &RunState,
    dir: &Path,
) -> Result<Option<String>, Refusal> {
    recover(repo, st, dir, Verb::Done)
}

fn recover(repo: &Repo, st: &RunState, dir: &Path, verb: Verb) -> Result<Option<String>, Refusal> {
    check(repo, st, dir, verb)?;
    let Some(top) = top(repo, st) else {
        return Ok(None);
    };
    let restored = match mutation::leftover(&top, dir) {
        Ok(Some(Pending {
            file,
            leftover: Leftover::Mutant,
        })) => Some(file),
        _ => None,
    };
    // Recovery checks the bytes again, so an edit made since the check above is kept.
    mutation::recover_leftover(&top, dir).map_err(|error| {
        refusal(
            verb,
            error.message,
            error.next.replace("call done again", verb.again()),
        )
    })?;
    Ok(restored)
}
