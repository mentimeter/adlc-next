//! Revert a review fix that still fails its checks after the last try (contract §6, "Review:
//! a fix that fails its checks").
//!
//! ADLC restores the reviewed tree from its own snapshot. It restores only the paths that
//! changed since that tree, outside run data. Each finding of the fix becomes not fixed, with
//! the failing check as its reason. ADLC commits the restore itself with hooks turned off.
use crate::{
    Result,
    state::{self, Group, PendingRevert, Phase, RevertedFix},
    step::Kind,
};
use serde_json::json;
use std::path::Path;

/// The commit message of the restore.
pub const MESSAGE: &str = "chore(adlc): revert the review fix that failed its checks";
/// The evidence of a statement whose step had a fix reverted: `{"schema", "reverted"}`.
pub const EVIDENCE: &str = "fix-reverted";
/// The schema of [`EVIDENCE`].
pub const SCHEMA: &str = "adlc.fix-reverted/1";

/// A check that proves a review fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    TestCommand,
    StaticChecks,
    Mutation,
}
impl Check {
    pub fn id(self) -> &'static str {
        match self {
            Self::TestCommand => "test-command",
            Self::StaticChecks => "static-checks",
            Self::Mutation => "mutation",
        }
    }
    /// The check with this id.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "test-command" => Some(Self::TestCommand),
            "static-checks" => Some(Self::StaticChecks),
            "mutation" => Some(Self::Mutation),
            _ => None,
        }
    }
    /// The check's name in a sentence.
    pub fn name(self) -> &'static str {
        match self {
            Self::TestCommand => "the test command",
            Self::StaticChecks => "the static checks",
            Self::Mutation => "mutation",
        }
    }
}

/// Where the fix failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At<'a> {
    /// The quick test rerun of the review step itself. The refusal message holds the rerun's
    /// failure.
    Rerun { message: &'a str },
    /// A later step that proves the fix: build, the static checks or mutation.
    Proof,
}

/// The result of a revert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Revert {
    /// ADLC restored the reviewed tree. `commit` is the commit id that made the restore,
    /// when the restore had a path to commit.
    Restored {
        ids: Vec<String>,
        paths: Vec<String>,
        commit: Option<String>,
    },
    /// ADLC cannot revert the reviewed tree. The owner runs `action`.
    Blocked { reason: String, action: String },
}

/// What completing a pending revert later did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingOutcome {
    Completed {
        review: String,
        step: String,
        check: String,
        ids: Vec<String>,
        paths: Vec<String>,
        commit: Option<String>,
    },
    Blocked {
        review: String,
        step: String,
        check: String,
        reason: String,
        action: String,
    },
}

/// Revert the last fix of `kind`, which failed `check` after the last try, at `step`. `None`
/// when there is no fix to revert: no pending fix, or the tree already holds no change of the
/// fix.
#[allow(clippy::too_many_arguments)]
pub fn revert(
    top: &Path,
    run_dir: &Path,
    run: &str,
    folder: &str,
    kind: Kind,
    step: &str,
    check: Check,
    at: At,
) -> Result<Option<Revert>> {
    let Some(mut state) = state::load_kind(run_dir, kind)? else {
        return Ok(None);
    };
    let (reviewed, snapshot, findings) = match at {
        At::Rerun { message } => {
            if state.phase != Phase::Fixing {
                return Ok(None);
            }
            let Some(failure) = crate::step::rerun_failure(run_dir, kind)? else {
                return Ok(None);
            };
            let Some(snapshot) = state.snapshot_commit.clone() else {
                return Ok(None);
            };
            if !message.contains(failure.trim()) {
                return Ok(None);
            }
            (state.to.clone(), snapshot, state.confirmed.clone())
        }
        At::Proof => {
            let Some(pending) = state.pending_fix.clone() else {
                return Ok(None);
            };
            if state.phase != Phase::Passed {
                return Ok(None);
            }
            (
                pending.reviewed.clone(),
                pending.snapshot.clone(),
                pending.findings.clone(),
            )
        }
    };
    let current = crate::snapshot::tree_in(top, Some(run_dir))?;
    let run_data = format!(".adlc/changes/{folder}/");
    // Run data stays as it is. A protected run file still counts: the fix must not change it.
    let paths: Vec<String> = crate::snapshot::paths(top, &reviewed, &current)?
        .into_iter()
        .filter(|path| !path.starts_with(&run_data) || state.frozen.contains(path))
        .collect();
    if paths.is_empty() {
        return Ok(None);
    }
    let pending = PendingRevert {
        head: head_commit(top)?,
        snapshot: snapshot.clone(),
        paths: paths.clone(),
        findings: findings.clone(),
        check: check.id().into(),
        reviewed: reviewed.clone(),
        step: step.into(),
    };
    // Save the record before the restore, so a failed restore or commit can finish later.
    state.pending_revert = Some(pending.clone());
    state::save_kind(run_dir, &state, kind)?;
    let (restore, action_restore) = match prepare_restore(top, &pending, &state.frozen)? {
        Ok(found) => found,
        Err((reason, action)) => return Ok(Some(Revert::Blocked { reason, action })),
    };
    let restore = match restore_paths_checked(top, run_dir, &pending, restore, action_restore)? {
        Ok(restore) => restore,
        Err((reason, action)) => return Ok(Some(Revert::Blocked { reason, action })),
    };
    let commit_paths = commit_paths(&pending.paths, &restore);
    let commit = if commit_paths.is_empty() {
        None
    } else {
        match commit_restore(top, &commit_paths) {
            Ok(commit) => Some(commit),
            Err(error) => {
                return Ok(Some(Revert::Blocked {
                    reason: format!("ADLC could not commit the restored tree: {error}"),
                    action: commit_action(&commit_paths),
                }));
            }
        }
    };
    let (ids, paths) = finish_revert(
        top,
        run_dir,
        run,
        kind,
        &mut state,
        &pending,
        commit.clone(),
    )?;
    Ok(Some(Revert::Restored { ids, paths, commit }))
}

/// Complete the pending revert of `kind`, if there is one. With `allow_work`, ADLC retries a
/// restore or commit that failed before; without it, ADLC only looks for the commit that the
/// owner made.
pub fn complete_pending(
    top: &Path,
    run_dir: &Path,
    run: &str,
    folder: &str,
    kind: Kind,
    allow_work: bool,
) -> Result<Option<PendingOutcome>> {
    let Some(mut state) = state::load_kind(run_dir, kind)? else {
        return Ok(None);
    };
    let Some(pending) = state.pending_revert.clone() else {
        return Ok(None);
    };
    let blocked = |reason: String, action: String| {
        Some(PendingOutcome::Blocked {
            review: kind.id().into(),
            step: pending.step.clone(),
            check: pending.check.clone(),
            reason,
            action,
        })
    };
    let head = head_commit(top)?;
    let commit = if head != pending.head && owner_recovery_commit(top, &head, &pending) {
        Some(head)
    } else if head != pending.head {
        let action = prepare_restore(top, &pending, &state.frozen)?
            .map(|(_, action)| action)
            .unwrap_or_else(|(_, action)| action);
        return Ok(blocked(
            "HEAD changed to a commit other than the revert commit.".into(),
            format!(
                "Move HEAD back to {} with `git reset --soft {}`. {action}",
                pending.head, pending.head
            ),
        ));
    } else {
        None
    };
    if let Some(commit) = commit {
        let (ids, paths) = finish_revert(
            top,
            run_dir,
            run,
            kind,
            &mut state,
            &pending,
            Some(commit.clone()),
        )?;
        return Ok(Some(PendingOutcome::Completed {
            review: kind.id().into(),
            step: pending.step,
            check: pending.check,
            ids,
            paths,
            commit: Some(commit),
        }));
    }
    if !allow_work {
        return Ok(None);
    }
    let _ = folder;
    let (restore, action_restore) = match prepare_restore(top, &pending, &state.frozen)? {
        Ok(found) => found,
        Err((reason, action)) => return Ok(blocked(reason, action)),
    };
    let restore = match restore_paths_checked(top, run_dir, &pending, restore, action_restore)? {
        Ok(restore) => restore,
        Err((reason, action)) => return Ok(blocked(reason, action)),
    };
    let commit_paths = commit_paths(&pending.paths, &restore);
    let commit = if commit_paths.is_empty() {
        None
    } else {
        match commit_restore(top, &commit_paths) {
            Ok(commit) => Some(commit),
            Err(error) => {
                return Ok(blocked(
                    format!("ADLC could not commit the restored tree: {error}"),
                    commit_action(&commit_paths),
                ));
            }
        }
    };
    let (ids, paths) = finish_revert(
        top,
        run_dir,
        run,
        kind,
        &mut state,
        &pending,
        commit.clone(),
    )?;
    Ok(Some(PendingOutcome::Completed {
        review: kind.id().into(),
        step: pending.step,
        check: pending.check,
        ids,
        paths,
        commit,
    }))
}

/// The paths whose restore and commit the owner started, or the reason and action when ADLC
/// cannot restore the recorded paths.
fn prepare_restore(
    top: &Path,
    pending: &PendingRevert,
    frozen: &[String],
) -> Result<std::result::Result<(adlc_paths::restore::PendingRestore, String), (String, String)>> {
    let restore = crate::step::restore_for(top, &pending.snapshot, &pending.paths)?
        .map(|(restore, _)| restore);
    let line = restore
        .as_ref()
        .and_then(|restore| restore.command_with_message(MESSAGE));
    let action = match &line {
        Some(line) => format!("Run `{line}` from the repository root, then call done."),
        None => format!(
            "Restore {} from ADLC's snapshot {} of the reviewed tree with `git restore --source={} --staged --worktree`, commit them, then call done.",
            pending.paths.join(", "),
            pending.snapshot,
            pending.snapshot
        ),
    };
    let protected: Vec<&String> = pending
        .paths
        .iter()
        .filter(|path| frozen.contains(path) || path.split('/').any(|part| part == ".git"))
        .collect();
    if !protected.is_empty() {
        return Ok(Err((
            format!(
                "The change since the reviewed tree touches protected paths, which ADLC does not restore: {}.",
                protected
                    .iter()
                    .map(|path| path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            action,
        )));
    }
    let (Some(restore), Some(_)) = (restore, line) else {
        return Ok(Err((
            format!(
                "ADLC cannot name each changed path in one restore of at most {} plain paths.",
                adlc_paths::restore::MAX_PATHS
            ),
            action,
        )));
    };
    Ok(Ok((restore, action)))
}

fn restore_paths_checked(
    top: &Path,
    run_dir: &Path,
    pending: &PendingRevert,
    restore: adlc_paths::restore::PendingRestore,
    action: String,
) -> Result<std::result::Result<adlc_paths::restore::PendingRestore, (String, String)>> {
    if let Err(error) = restore_paths(top, &restore) {
        return Ok(Err((
            format!("ADLC could not restore the reviewed tree: {error}"),
            action,
        )));
    }
    let after = crate::snapshot::tree_in(top, Some(run_dir))?;
    if crate::snapshot::paths(top, &pending.reviewed, &after)?
        .iter()
        .any(|path| pending.paths.contains(path))
    {
        return Ok(Err((
            "The restore left a changed path that differs from the reviewed tree.".into(),
            action,
        )));
    }
    Ok(Ok(restore))
}

fn commit_paths(paths: &[String], restore: &adlc_paths::restore::PendingRestore) -> Vec<String> {
    paths
        .iter()
        .filter(|path| restore.commit.contains(path))
        .cloned()
        .collect()
}

fn commit_action(paths: &[String]) -> String {
    format!(
        "Run `git commit -m \"{MESSAGE}\" -- {}` from the repository root, then call done.",
        paths.join(" ")
    )
}

/// Stage the paths that only the working tree holds, then restore every path, in the index and
/// the working tree, from the snapshot.
fn restore_paths(top: &Path, restore: &adlc_paths::restore::PendingRestore) -> Result<()> {
    if !restore.add.is_empty() {
        crate::snapshot::output(
            crate::snapshot::write_command(top)?
                .args(["add", "--"])
                .args(&restore.add),
        )?;
    }
    crate::snapshot::output(
        crate::snapshot::write_command(top)?
            .args([
                "restore",
                &format!("--source={}", restore.source),
                "--staged",
                "--worktree",
                "--",
            ])
            .args(&restore.paths),
    )?;
    Ok(())
}

fn commit_restore(top: &Path, paths: &[String]) -> std::result::Result<String, String> {
    let mut command = adlc_evidence::git_checkout_command(top)
        .map_err(|error| format!("{} {}", error.message, error.next))?;
    command.args([
        "--literal-pathspecs",
        "commit",
        "--no-verify",
        "-q",
        "-m",
        MESSAGE,
        "--",
    ]);
    command.args(paths);
    let _refs = adlc_evidence::git_runs(&command);
    let output = command
        .output()
        .map_err(|error| format!("Cannot run git commit: {error}."))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if error.is_empty() {
            "git commit failed.".into()
        } else {
            error
        });
    }
    head_commit(top)
}

fn head_commit(top: &Path) -> Result<String> {
    crate::snapshot::text(top, &["rev-parse", "--verify", "HEAD^{commit}"])
        .map(|text| text.trim().to_string())
}

fn finish_revert(
    top: &Path,
    run_dir: &Path,
    run: &str,
    kind: Kind,
    state: &mut state::State,
    pending: &PendingRevert,
    commit: Option<String>,
) -> Result<(Vec<String>, Vec<String>)> {
    let check = Check::from_id(&pending.check)
        .ok_or_else(|| "The pending revert names an unknown check. Restore the saved run state, then call done.".to_string())?;
    let reason = format!(
        "The fix failed {} after the last try, so ADLC reverted it.",
        check.name()
    );
    // The findings that the fixer gave up keep their reason and are not reverted findings.
    let mut given_up_ids = std::collections::BTreeSet::new();
    for entry in state.given_up.clone() {
        if let Some(finding) = state
            .confirmed
            .iter()
            .find(|finding| finding.id == entry.id)
            .or_else(|| pending.findings.iter().find(|f| f.id == entry.id))
            .cloned()
        {
            state.name_unfixed(kind, Group::NotFixed, &finding, Some(entry.reason));
            given_up_ids.insert(finding.id);
        }
    }
    state.given_up.clear();
    let mut ids = Vec::new();
    for finding in &pending.findings {
        if given_up_ids.contains(&finding.id) {
            continue;
        }
        state.name_unfixed(kind, Group::NotFixed, finding, Some(reason.clone()));
        if let Some(entry) = state.unfixed.iter().find(|u| u.finding.id == finding.id) {
            ids.push(entry.id.clone());
        }
    }
    if let Some(before) = state.pending_fix.clone() {
        // The step passed with the fix. It passes once more without it, so its statement
        // records the revert.
        state.fixed_paths = before.fixed_paths;
        state.unreviewed_fix = before.unreviewed_fix;
        state.fixes = before.fixes;
        state.evidence.retain(|e| {
            e.name != adlc_evidence::FIX_PATHS_EVIDENCE
                && e.name != adlc_evidence::FIX_REVIEW_EVIDENCE
        });
        state.evidence.extend(before.fix_evidence);
        state.restate = true;
        // The follow-ups that the fix changed are open again.
        for entry in &mut state.unfixed {
            if entry.fixed_in.as_deref() == Some(before.reviewed.as_str()) {
                entry.fixed_in = None;
            }
        }
    }
    state.pending_fix = None;
    state.pending_revert = None;
    state.fix_check = None;
    state.final_fix = false;
    state.phase = Phase::Passed;
    state.reverted.push(RevertedFix {
        check: pending.check.clone(),
        paths: pending.paths.clone(),
        ids: ids.clone(),
        commit,
    });
    let record = json!({"schema": SCHEMA, "reverted": state.reverted});
    let mut evidence = adlc_evidence::put_evidence(
        top,
        run,
        adlc_evidence::EvidenceKind::TestOutput,
        record.to_string().as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    evidence.name = EVIDENCE.into();
    state.evidence.retain(|e| e.name != EVIDENCE);
    state.evidence.push(evidence);
    let after = crate::snapshot::tree_in(top, Some(run_dir))?;
    crate::step::pin_tree(top, run, &pending.reviewed, kind, state, &after)?;
    state.to = after;
    crate::step::clear_rerun_failure(run_dir, kind)?;
    state::save_kind(run_dir, state, kind)?;
    Ok((ids, pending.paths.clone()))
}

/// Whether `commit` is a commit that the owner made to finish the pending revert: it has
/// `MESSAGE`, one parent at the recorded HEAD, changes only recorded paths, and leaves every
/// recorded path with the snapshot's content.
pub fn owner_recovery_commit(top: &Path, commit: &str, pending: &PendingRevert) -> bool {
    if !adlc_evidence::object_id(commit) {
        return false;
    }
    let Some(parents) = git_text(
        top,
        &[
            "rev-list",
            "--parents",
            "--max-count=1",
            "--end-of-options",
            commit,
        ],
    ) else {
        return false;
    };
    let parts: Vec<&str> = parents.split_whitespace().collect();
    let [id, parent] = parts.as_slice() else {
        return false;
    };
    if *id != commit || *parent != pending.head {
        return false;
    }
    let Some(subject) = git_text(
        top,
        &["log", "-1", "--format=%s", "--end-of-options", commit],
    ) else {
        return false;
    };
    if subject.trim() != MESSAGE {
        return false;
    }
    let Some(raw) = git_text(
        top,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--name-only",
            "--end-of-options",
            parent,
            id,
        ],
    ) else {
        return false;
    };
    let changed: Vec<&str> = raw.split('\0').filter(|path| !path.is_empty()).collect();
    if changed.is_empty()
        || changed
            .iter()
            .any(|path| !pending.paths.iter().any(|known| known == path))
    {
        return false;
    }
    let mut args = vec![
        "--literal-pathspecs",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--name-only",
        "--end-of-options",
        commit,
        pending.snapshot.as_str(),
        "--",
    ];
    args.extend(pending.paths.iter().map(String::as_str));
    let Some(diff) = git_text(top, &args) else {
        return false;
    };
    diff.trim().is_empty()
}

fn git_text(top: &Path, args: &[&str]) -> Option<String> {
    let mut command = crate::snapshot::command(top).ok()?;
    command.args(args);
    let output = adlc_evidence::git_output(&mut command, &[]).ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}
