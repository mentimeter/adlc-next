//! The default-branch side of a retroactive run's branch after an update merge or a conflict
//! resolution (contract §6, "Retroactive mode").
//!
//! A retroactive run measures its own test changes from the recorded head `H`. When HEAD
//! merges origin's default branch, `H..HEAD` also holds every commit that the default branch
//! got after the recorded base `B`. A test that the default branch deleted or changed there is
//! not the run's change. Plain git separates the two sides: `T` is the newest default-branch
//! commit in HEAD's history, the merge base of HEAD and the default tip, and `B..T` is what
//! the default branch changed.
use crate::manifest::Pack;
use crate::test_data::{self, TestData};
use crate::test_removal::{self, Records, RemovedTest};
use adlc_signals::Diff;
use std::path::Path;

/// What origin's default branch changed in test files between a retroactive run's recorded
/// base and the newest default-branch commit that HEAD merged.
#[derive(Debug, Clone)]
pub struct DefaultSide {
    base: String,
    merged: String,
    removed: Vec<RemovedTest>,
}

fn git_text(top: &Path, args: &[&str]) -> Option<String> {
    let out = crate::changes::git(top, args).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn ancestor(top: &Path, older: &str, newer: &str) -> bool {
    crate::changes::git(
        top,
        &[
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            older,
            newer,
        ],
    )
    .is_ok_and(|out| out.status.success())
}

/// The object id of `path` in the commit or tree `treeish`, or `None` when it has none.
fn blob(top: &Path, treeish: &str, path: &str) -> Option<String> {
    git_text(
        top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{treeish}:{path}"),
        ],
    )
}

impl DefaultSide {
    /// The default-branch side of `head` for the recorded base `base`, with `default_tip` the
    /// tip of origin's default branch. `None` when HEAD merged no default-branch commit after
    /// `base`, or when the tip is unknown: every change after the recorded head then counts as
    /// the run's.
    pub fn read(
        top: &Path,
        base: &str,
        head: &str,
        default_tip: Option<&str>,
        packs: &[Pack],
        data: &TestData,
    ) -> Result<Option<Self>, String> {
        let Some(tip) = default_tip else {
            return Ok(None);
        };
        let Some(merged) = git_text(top, &["merge-base", "--end-of-options", head, tip]) else {
            return Ok(None);
        };
        let Some(base) = git_text(
            top,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{base}^{{commit}}"),
            ],
        ) else {
            return Ok(None);
        };
        if merged == base || !ancestor(top, &base, &merged) {
            return Ok(None);
        }
        let is_test = |path: &str| test_data::is_test_or_data(packs, data, path);
        let diff = adlc_signals::diff_between_renames_matching(top, &base, &merged, is_test)
            .map_err(|error| {
                format!(
                    "Cannot read the default branch's test diff after the recorded base: {error}"
                )
            })?;
        Ok(Some(Self {
            removed: test_removal::removed_tests(&diff, packs, data),
            base,
            merged,
        }))
    }

    /// The newest default-branch commit that HEAD merged.
    pub fn merged(&self) -> &str {
        &self.merged
    }

    /// Leaves out of `diff`, a diff from the recorded head `recorded` to `head`, each file
    /// that only the default branch changed: the recorded head holds the base's version and
    /// `head` holds the merged default-branch version, at the old and the new path.
    pub fn drop_default_files(&self, top: &Path, recorded: &str, head: &str, diff: &mut Diff) {
        diff.files.retain(|file| {
            let old = file.status.renamed_from().unwrap_or(&file.path);
            let untouched_at_recorded = blob(top, recorded, old) == blob(top, &self.base, old);
            let default_version = [old, file.path.as_str()]
                .iter()
                .all(|path| blob(top, head, path) == blob(top, &self.merged, path));
            let default_changed = [old, file.path.as_str()]
                .iter()
                .any(|path| blob(top, &self.base, path) != blob(top, &self.merged, path));
            !(untouched_at_recorded && default_version && default_changed)
        });
    }

    /// Leaves out of `removed` each test that the default branch removed itself. A test that
    /// a removal record names stays, so an earlier record of the run still matches.
    pub fn drop_default_removals(&self, removed: &mut Vec<RemovedTest>, records: &Records) {
        removed.retain(|entry| {
            records.removals.iter().any(|record| {
                record.path == entry.path && test_removal::names_test(&entry.test, &record.test)
            }) || !self.removed.contains(entry)
        });
    }
}
