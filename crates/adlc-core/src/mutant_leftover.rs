//! A mutant that a stopped or interrupted mutation step left in a source file.
//!
//! The mutation step journals each mutant in `<run dir>/mutation/restore.json` and keeps the
//! original bytes in `restore.bin`. `stop` and `status` read that journal, so no command leaves a
//! mutated file behind in silence. Recovery follows the mutator's rules and never overwrites a
//! later edit.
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
    if repo.branch == st.branch {
        return Some(repo.top.clone());
    }
    let branch = st.branch.as_deref()?;
    crate::dashboard::worktrees(&repo.common_dir)
        .into_iter()
        .find(|(_, b)| b.as_deref() == Some(branch))
        .map(|(path, _)| path)
}

fn find(repo: &Repo, st: &RunState, dir: &Path) -> Option<Found> {
    let journal = dir.join("mutation/restore.json");
    match std::fs::symlink_metadata(&journal) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        _ => {}
    }
    let Some(top) = top(repo, st) else {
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
    let open = st.status == crate::state::RunStatus::Open;
    match find(repo, st, dir)? {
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
                        format!(
                            "Call done to continue the mutation step, or run adlc-next stop. Both restore `{file}` first."
                        )
                    } else {
                        format!(
                            "Copy `{}` over `{file}`, then remove restore.json and restore.bin beside it.",
                            dir.join("mutation/restore.bin").display()
                        )
                    },
                ),
                Leftover::Changed | Leftover::BadBackup => {
                    refused(&pending, dir, "call status again")
                }
            };
            Some(json!({
                "file": file, "state": label(pending.leftover), "message": message, "next": next,
            }))
        }
    }
}

fn refusal(message: String, next: String) -> Refusal {
    Refusal::new(
        "mutant-leftover",
        format!("The run was not stopped. {message}"),
        next,
    )
    .for_owner()
}

/// Refuse a stop that would leave a mutant the core cannot restore. Changes no file.
pub(crate) fn check_stop(repo: &Repo, st: &RunState, dir: &Path) -> Result<(), Refusal> {
    match find(repo, st, dir) {
        None => Ok(()),
        Some(Found::Unchecked { message, next }) => Err(refusal(message, next)),
        Some(Found::Journal(pending)) => match pending.leftover {
            Leftover::Mutant | Leftover::Restored => Ok(()),
            Leftover::Changed | Leftover::BadBackup => {
                let (message, next) = refused(&pending, dir, "run adlc-next stop again");
                Err(refusal(message, next))
            }
        },
    }
}

/// Restore a leftover mutant before the run stops. Returns the restored file, if any.
/// Refuses, and changes no file, when the source changed after the mutant.
pub(crate) fn recover_for_stop(
    repo: &Repo,
    st: &RunState,
    dir: &Path,
) -> Result<Option<String>, Refusal> {
    check_stop(repo, st, dir)?;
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
            error.message,
            error
                .next
                .replace("call done again", "run adlc-next stop again"),
        )
    })?;
    Ok(restored)
}
