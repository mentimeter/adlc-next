//! Revert a review fix that still fails its checks after the last try (contract §6, "Review:
//! a fix that fails its checks").
//!
//! The core restores the reviewed tree from its own snapshot. It restores only the paths that
//! changed since that tree, outside run data. Each finding of the fix becomes not fixed, with
//! the failing check as its reason.
use crate::{
    Result,
    state::{self, Group, Phase, RevertedFix},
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
    /// The core restored the reviewed tree. `commit` is the command line that commits the
    /// restore, when the commit has a path to name.
    Restored {
        ids: Vec<String>,
        paths: Vec<String>,
        commit: Option<String>,
    },
    /// The core cannot restore the reviewed tree. The owner runs `action`.
    Blocked { reason: String, action: String },
}

/// Revert the last fix of `kind`, which failed `check` after the last try. `None` when there
/// is no fix to revert: no pending fix, or the tree already holds no change of the fix.
pub fn revert(
    top: &Path,
    run_dir: &Path,
    run: &str,
    folder: &str,
    kind: Kind,
    check: Check,
    at: At,
) -> Result<Option<Revert>> {
    let Some(mut state) = state::load_kind(run_dir, kind)? else {
        return Ok(None);
    };
    let (reviewed, snapshot, findings, before) = match at {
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
            (state.to.clone(), snapshot, state.confirmed.clone(), None)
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
                Some(pending),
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
    let restore = crate::step::restore_for(top, &snapshot, &paths)?.map(|(restore, _)| restore);
    let line = restore
        .as_ref()
        .and_then(|restore| restore.command_with_message(MESSAGE));
    let action = match &line {
        Some(line) => format!("Run `{line}` from the repository root, then reply retry."),
        None => format!(
            "Restore {} from the core's snapshot {snapshot} of the reviewed tree with `git restore --source={snapshot} --staged --worktree`, commit them, then reply retry.",
            paths.join(", ")
        ),
    };
    let blocked = |reason: String| {
        Ok(Some(Revert::Blocked {
            reason,
            action: action.clone(),
        }))
    };
    let protected: Vec<&String> = paths
        .iter()
        .filter(|path| state.frozen.contains(path) || path.split('/').any(|part| part == ".git"))
        .collect();
    if !protected.is_empty() {
        return blocked(format!(
            "The change since the reviewed tree touches protected paths, which the core does not restore: {}.",
            protected
                .iter()
                .map(|path| path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let (Some(restore), Some(_)) = (restore, line) else {
        return blocked(format!(
            "The core cannot name each changed path in one restore of at most {} plain paths.",
            adlc_paths::restore::MAX_PATHS
        ));
    };
    if let Err(error) = restore_paths(top, &restore) {
        return blocked(format!(
            "The core could not restore the reviewed tree: {error}"
        ));
    }
    let after = crate::snapshot::tree_in(top, Some(run_dir))?;
    if crate::snapshot::paths(top, &reviewed, &after)?
        .iter()
        .any(|path| paths.contains(path))
    {
        return blocked(
            "The restore left a changed path that differs from the reviewed tree.".into(),
        );
    }
    let reason = format!(
        "The fix failed {} after the last try, so the core reverted it.",
        check.name()
    );
    let mut ids = Vec::new();
    for finding in &findings {
        state.name_unfixed(kind, Group::NotFixed, finding, Some(reason.clone()));
        if let Some(entry) = state.unfixed.iter().find(|u| u.finding.id == finding.id) {
            ids.push(entry.id.clone());
        }
    }
    if let Some(before) = before {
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
    state.fix_check = None;
    state.final_fix = false;
    state.phase = Phase::Passed;
    state.reverted.push(RevertedFix {
        check: check.id().into(),
        paths: paths.clone(),
        ids: ids.clone(),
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
    crate::step::pin_tree(top, run, &reviewed, kind, &mut state, &after)?;
    state.to = after;
    crate::step::clear_rerun_failure(run_dir, kind)?;
    state::save_kind(run_dir, &state, kind)?;
    let commit = (!restore.commit.is_empty()).then(|| {
        format!(
            "git commit -m \"{MESSAGE}\" -- {}",
            paths
                .iter()
                .filter(|path| restore.commit.contains(path))
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        )
    });
    Ok(Some(Revert::Restored { ids, paths, commit }))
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
