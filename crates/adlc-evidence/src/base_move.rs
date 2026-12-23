//! A person's move of an approved run onto a newer base (contract 7.1, "Move an approved run
//! onto a newer base: `adlc-next move`", and 9.2, "Kinds of statement").
//!
//! The `base-move` statement is a boundary in the run's chain. Statements before it stay in
//! the chain, signed as they were, but no check counts them as evidence for the moved change.

use crate::Error;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

/// The step name of the statement that marks a move onto a newer base.
pub const BASE_MOVE_STEP: &str = "base-move";

/// The name of the only evidence entry of a `base-move` statement. It holds the move record.
pub const BASE_MOVE_EVIDENCE: &str = "base-move";

/// The schema of the move record.
pub const BASE_MOVE_SCHEMA: &str = "adlc.base-move/1";

/// The most commits that one move replays.
pub const BASE_MOVE_COMMIT_LIMIT: usize = 200;

/// The most frozen files that one move record lists.
pub const BASE_MOVE_FROZEN_LIMIT: usize = 2000;

/// What a move did: the two bases, the replayed commits and the frozen tests that it kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaseMoveRecord {
    pub schema: String,
    /// The run base before the move.
    pub from: String,
    /// The run base after the move: a commit of origin's default branch.
    pub to: String,
    /// The tip of the run branch before the move.
    pub head: String,
    /// The tip of the replayed commits.
    pub moved: String,
    /// The subject commit of the last passing `test-first` statement before the move. It is
    /// absent when no `test-first` passed after the plan approval: the run moved at `premortem`
    /// or `test-first`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_first: Option<String>,
    /// The replayed commit of `test_first`. The branch stays there until `test-first`
    /// passes again on the newer base. Without `test_first`, it is `moved`.
    pub boundary: String,
    /// The tests that `test_first` froze, with their blobs. The replay keeps each blob. It is
    /// empty without `test_first`, and can be empty with `no_test_proof`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frozen: Vec<FrozenFile>,
    /// Whether `test_first` passed with a person's approved no-test proof (contract §6, "No
    /// new test"). Such a pass froze no test, so the move keeps none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_test_proof: bool,
    /// Each replayed commit, oldest first.
    pub commits: Vec<ReplayedCommit>,
    /// Whether the person's git signer signed the replayed commits.
    pub signed: bool,
}

/// One frozen test and its blob id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrozenFile {
    pub path: String,
    pub blob: String,
}

/// One commit and its replay on the newer base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplayedCommit {
    pub from: String,
    pub to: String,
}

impl BaseMoveRecord {
    /// What is wrong with the record's shape, or `None` when the shape holds.
    pub fn shape_problem(&self) -> Option<&'static str> {
        let oid = crate::object_id;
        if self.schema != BASE_MOVE_SCHEMA {
            return Some("has an unknown schema");
        }
        if ![
            &self.from,
            &self.to,
            &self.head,
            &self.moved,
            &self.boundary,
        ]
        .iter()
        .all(|id| oid(id))
            || self.test_first.as_deref().is_some_and(|id| !oid(id))
        {
            return Some("names a commit that is not an object id");
        }
        if self.from == self.to {
            return Some("names the same base twice");
        }
        if self.commits.is_empty() || self.commits.len() > BASE_MOVE_COMMIT_LIMIT {
            return Some("lists no replayed commit, or too many");
        }
        if self
            .commits
            .iter()
            .any(|commit| !oid(&commit.from) || !oid(&commit.to))
        {
            return Some("lists a replayed commit that is not an object id");
        }
        if self.commits.last().is_none_or(|last| last.to != self.moved)
            || self
                .commits
                .last()
                .is_none_or(|last| last.from != self.head)
        {
            return Some("does not end its replayed commits at the moved head");
        }
        let Some(test_first) = &self.test_first else {
            // No test-first passed before the move: the core holds no work back.
            if self.no_test_proof {
                return Some("claims a no-test proof without a test-first commit");
            }
            if self.boundary != self.moved {
                return Some("holds work back without a test-first commit");
            }
            if !self.frozen.is_empty() {
                return Some("lists tests of test-first without a test-first commit");
            }
            return None;
        };
        let boundary = self.commits.iter().find(|c| &c.from == test_first);
        if boundary.is_none_or(|commit| commit.to != self.boundary) {
            return Some("does not replay the test-first commit as its boundary");
        }
        if (self.frozen.is_empty() && !self.no_test_proof)
            || self.frozen.len() > BASE_MOVE_FROZEN_LIMIT
        {
            return Some("lists no test of test-first, or too many");
        }
        if self
            .frozen
            .windows(2)
            .any(|pair| pair[0].path >= pair[1].path)
            || self
                .frozen
                .iter()
                .any(|file| file.path.is_empty() || !oid(&file.blob))
        {
            return Some("lists tests of test-first that are not sorted, unique and named by blob");
        }
        None
    }
}

/// Whether `evidence` is the one entry that a `base-move` statement carries.
pub fn base_move_evidence(evidence: &[crate::EvidenceRef]) -> bool {
    matches!(evidence, [entry] if entry.name == BASE_MOVE_EVIDENCE)
}

/// The index of the first statement after the last `base-move` statement of `steps`, or 0
/// when there is none. Checks count only the statements from this index on.
pub fn after_base_move<'a>(steps: impl IntoIterator<Item = &'a str>) -> usize {
    steps
        .into_iter()
        .enumerate()
        .filter(|(_, step)| *step == BASE_MOVE_STEP)
        .last()
        .map_or(0, |(index, _)| index + 1)
}

/// Regular-file blob ids of `paths` at `commit`, read with the trusted git. A path
/// that is missing or not a regular file is left out.
pub fn regular_blobs(
    top: &Path,
    commit: &str,
    paths: &[String],
) -> Result<BTreeMap<String, String>, Error> {
    if paths.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut command = crate::git_read_command(top)?;
    command
        .args(["ls-tree", "-z", "--end-of-options", commit, "--"])
        .args(paths);
    let output = crate::git_output(&mut command, &[]).map_err(|error| {
        Error::new(
            format!("Cannot read the test objects: {error}."),
            "Fetch the run's commits, then retry.",
        )
    })?;
    if !output.status.success() {
        return Err(Error::new(
            format!(
                "Cannot read the test objects at {commit}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            "Fetch the run's commits, then retry.",
        ));
    }
    let mut blobs = BTreeMap::new();
    for entry in output.stdout.split(|byte| *byte == 0) {
        let Ok(entry) = std::str::from_utf8(entry) else {
            continue;
        };
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split(' ');
        if let (Some(mode), Some("blob"), Some(oid)) = (parts.next(), parts.next(), parts.next())
            && matches!(mode, "100644" | "100755")
            && paths.iter().any(|wanted| wanted == path)
        {
            blobs.insert(path.to_owned(), oid.to_owned());
        }
    }
    Ok(blobs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(c: char) -> String {
        std::iter::repeat_n(c, 40).collect()
    }

    fn record() -> BaseMoveRecord {
        BaseMoveRecord {
            schema: BASE_MOVE_SCHEMA.into(),
            from: oid('1'),
            to: oid('2'),
            head: oid('4'),
            moved: oid('6'),
            test_first: Some(oid('3')),
            boundary: oid('5'),
            frozen: vec![FrozenFile {
                path: "tests/a.rs".into(),
                blob: oid('a'),
            }],
            no_test_proof: false,
            commits: vec![
                ReplayedCommit {
                    from: oid('3'),
                    to: oid('5'),
                },
                ReplayedCommit {
                    from: oid('4'),
                    to: oid('6'),
                },
            ],
            signed: false,
        }
    }

    #[test]
    fn record_shapes() {
        type Edit = Box<dyn Fn(&mut BaseMoveRecord)>;
        let cases: Vec<(&str, Edit, bool)> = vec![
            ("valid", Box::new(|_| {}), true),
            ("schema", Box::new(|r| r.schema = "x".into()), false),
            ("same base", Box::new(|r| r.from = r.to.clone()), false),
            ("bad id", Box::new(|r| r.moved = "HEAD".into()), false),
            ("no commits", Box::new(|r| r.commits.clear()), false),
            ("moved is not last", Box::new(|r| r.moved = oid('5')), false),
            (
                "boundary not replayed",
                Box::new(|r| r.boundary = oid('7')),
                false,
            ),
            ("no frozen", Box::new(|r| r.frozen.clear()), false),
            (
                "no frozen, with a no-test proof",
                Box::new(|r| {
                    r.frozen.clear();
                    r.no_test_proof = true;
                }),
                true,
            ),
            (
                "no-test proof without test-first",
                Box::new(|r| {
                    r.test_first = None;
                    r.boundary = r.moved.clone();
                    r.frozen.clear();
                    r.no_test_proof = true;
                }),
                false,
            ),
            (
                "bad test-first id",
                Box::new(|r| r.test_first = Some("HEAD".into())),
                false,
            ),
            (
                "no test-first",
                Box::new(|r| {
                    r.test_first = None;
                    r.boundary = r.moved.clone();
                    r.frozen.clear();
                }),
                true,
            ),
            (
                "no test-first, with held work",
                Box::new(|r| {
                    r.test_first = None;
                    r.frozen.clear();
                }),
                false,
            ),
            (
                "no test-first, with frozen tests",
                Box::new(|r| {
                    r.test_first = None;
                    r.boundary = r.moved.clone();
                }),
                false,
            ),
            (
                "unsorted frozen",
                Box::new(|r| {
                    r.frozen.insert(
                        0,
                        FrozenFile {
                            path: "tests/b.rs".into(),
                            blob: oid('b'),
                        },
                    )
                }),
                false,
            ),
        ];
        for (name, edit, valid) in cases {
            let mut r = record();
            edit(&mut r);
            assert_eq!(r.shape_problem().is_none(), valid, "{name}");
        }
    }

    #[test]
    fn checks_start_after_the_last_move() {
        for (steps, expected) in [
            (vec![], 0),
            (vec!["plan-approval", "build"], 0),
            (vec!["plan-approval", "base-move", "plan-approval"], 2),
            (vec!["base-move", "test-first", "base-move"], 3),
        ] {
            assert_eq!(
                after_base_move(steps.iter().copied()),
                expected,
                "{steps:?}"
            );
        }
    }
}
