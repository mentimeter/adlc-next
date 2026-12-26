//! Rename facts for test files that moved in `base-proof` (contract §6, "`base-proof`").
//!
//! Git's rename-aware diff from the run base pairs a new test path with the old path that
//! existed at the base. The normalised test bodies of the two files decide whether every
//! test of the new file moved unchanged or whether the new file adds or changes tests.
use crate::manifest::Pack;
use crate::test_data::{self, TestData};
use crate::test_removal;
use adlc_signals::{Diff, Status};
use std::collections::BTreeSet;

/// A test file that git detected as renamed from a path at the base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rename {
    pub(crate) new_path: String,
    pub(crate) old_path: String,
    /// The number of tests in the new file.
    pub(crate) tests: usize,
    /// The number of tests in the new file whose normalised body matches a test of the old
    /// file.
    pub(crate) matched: usize,
}

/// The test-file renames in the rename-aware diff from the base whose old path exists in
/// `base_files`.
pub(crate) fn collect(
    diff: &Diff,
    packs: &[Pack],
    data: &TestData,
    base_files: &BTreeSet<String>,
) -> Vec<Rename> {
    let is_test = |path: &str| test_data::is_test_or_data(packs, data, path);
    let mut renames = Vec::new();
    for file in &diff.files {
        let Status::Renamed { from } = &file.status else {
            continue;
        };
        if !base_files.contains(from) || !is_test(from) || !is_test(&file.path) {
            continue;
        }
        let matched = test_removal::matched_test_bodies(
            packs,
            from,
            file.old.as_deref().unwrap_or_default(),
            &file.path,
            file.new.as_deref().unwrap_or_default(),
        );
        renames.push(Rename {
            new_path: file.path.clone(),
            old_path: from.clone(),
            tests: matched.tests,
            matched: matched.matched,
        });
    }
    renames.sort_by(|a, b| a.new_path.cmp(&b.new_path));
    renames
}
