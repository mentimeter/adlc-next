//! The prefix rule of `existing-test-change` (contract §5, "`existing-test-change`").
//!
//! A test file that exists at the comparison commit is changed when it is deleted,
//! renamed away, changes to or from a symlink, is binary, or does not keep the old lines
//! as an exact prefix. Appended focus or skip markers also count. A path that is test
//! data and not a pack test file counts for any change, an append too.
use crate::manifest::Pack;
use crate::test_data::{self, TestData};
use adlc_signals::{Diff, Status};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

/// One test file whose committed change raises `existing-test-change`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExistingTestChange<'a> {
    pub path: &'a str,
    pub marker_line: Option<(&'a str, &'a str)>,
}

/// The test files in `diff` that count as existing tests at the diff's base commit.
/// The result is sorted by path. A path that appears more than once is listed once.
pub fn changes<'a>(
    diff: &'a Diff,
    packs: &'a [Pack],
    data: &TestData,
) -> Vec<ExistingTestChange<'a>> {
    let is_test = |path: &str| test_data::is_test_or_data(packs, data, path);
    let is_data = |path: &str| !packs.iter().any(|pack| pack.is_test(path)) && data.covers(path);
    let mut changes: BTreeMap<&'a str, ExistingTestChange<'a>> = BTreeMap::new();
    for file in &diff.files {
        let path = file.status.renamed_from().unwrap_or(&file.path);
        if !is_test(path) {
            continue;
        }
        let mut matching_packs = packs.iter().filter(|pack| pack.is_test(path));
        let mut marker_line = None;
        let changed = match file.status {
            Status::Added => false,
            Status::Deleted | Status::Renamed { .. } => true,
            _ if file.symlink_changed => true,
            Status::ModeOnly => false,
            Status::Modified if file.binary => true,
            Status::Modified => {
                // Inserting anything inside existing tests can disable them.
                // Keep the old lines intact through the last non-blank line.
                let mut old: Vec<_> = file
                    .old
                    .as_deref()
                    .unwrap_or_default()
                    .split('\n')
                    .collect();
                while old.last().is_some_and(|line| line.trim().is_empty()) {
                    old.pop();
                }
                let mut appended = file.new.as_deref().unwrap_or_default();
                let keeps_old = old.into_iter().all(|line| {
                    let (next, rest) = appended.split_once('\n').unwrap_or((appended, ""));
                    appended = rest;
                    next == line
                });
                if keeps_old
                    && let Some((marker, offset)) =
                        matching_packs.find_map(|pack| pack.find_test_focus_skip_marker(appended))
                {
                    let start = appended[..offset].rfind('\n').map_or(0, |pos| pos + 1);
                    let end = appended[offset..]
                        .find('\n')
                        .map_or(appended.len(), |pos| offset + pos);
                    marker_line = Some((marker, &appended[start..end]));
                }
                // An appended data line can override or disable an earlier case.
                !keeps_old || marker_line.is_some() || (is_data(path) && file.old != file.new)
            }
        };
        if !changed {
            continue;
        }
        let change = ExistingTestChange { path, marker_line };
        changes
            .entry(path)
            .and_modify(|known| {
                if known.marker_line.is_none() {
                    known.marker_line = change.marker_line;
                }
            })
            .or_insert(change);
    }
    changes.into_values().collect()
}

/// Why a retroactive plan's preserved-behaviour no-new-test route is ignored: the plan or the
/// recorded change updates existing tests, so tests are still required.
pub fn preserved_route_ignored(
    plan_changes_tests: bool,
    branch_changes_tests: bool,
) -> Option<&'static str> {
    (plan_changes_tests || branch_changes_tests)
        .then_some("the change updates existing tests, so tests are still required")
}

/// The ignored-route reason for a retroactive change, or `None` when the claim holds. Only the
/// recorded change `B..H` counts; a later `H..HEAD` edit stays on the preserved-behaviour route
/// and its refusal. A config-only change keeps its own no-test route.
pub fn preserved_route_ignored_in_change(
    top: &Path,
    base: &str,
    recorded: &str,
    folder: &str,
    plan_changes_tests: bool,
    packs: &[Pack],
    data: &TestData,
) -> Option<&'static str> {
    if adlc_signals::config_only_between(top, base, recorded, folder).unwrap_or(false) {
        return None;
    }
    let branch_changes_tests = !plan_changes_tests
        && preserved_changes(top, base, recorded, recorded, packs, data)
            .is_ok_and(|paths| !paths.is_empty());
    preserved_route_ignored(plan_changes_tests, branch_changes_tests)
}

/// The tests that the preserved-behaviour route refuses to lose or weaken. A test file that
/// exists at the run base `B` is checked in `B..H`; a test file that exists at the recorded
/// head `H` is checked in `H..HEAD` with the same prefix rule. The result is sorted by path.
pub fn preserved_changes(
    top: &Path,
    base: &str,
    recorded: &str,
    head: &str,
    packs: &[Pack],
    data: &TestData,
) -> io::Result<Vec<String>> {
    let is_test = |path: &str| test_data::is_test_or_data(packs, data, path);
    let mut changed = BTreeSet::new();
    for (from, to, renames) in [(base, recorded, false), (recorded, head, true)] {
        if from == to {
            continue;
        }
        let diff = if renames {
            adlc_signals::diff_between_renames(top, from, to)?
        } else {
            adlc_signals::diff_between_matching(top, from, to, is_test)?
        };
        for change in changes(&diff, packs, data) {
            changed.insert(change.path.to_owned());
        }
    }
    Ok(changed.into_iter().collect())
}
