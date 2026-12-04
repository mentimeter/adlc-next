//! The record of the failed test targets of the last `build` check (contract §6, "A test
//! outside the change fails").
//!
//! The record only names what failed. It never makes a check pass, and the gate does not
//! read it. The core reads it when the builder reports a test it may not change, so the
//! owner's question says what actually failed.
use crate::PackError;
use serde_json::{Value, json};
use std::path::Path;

/// The run file that names the failed test targets of the last failed `build` check.
pub const FILE: &str = "build-test-failure.json";

/// The failed integration test targets of a test command at `build`, by kind.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TestFailure {
    /// The tree that the check ran on.
    pub tree: String,
    /// Targets of tests that `test-first` or `base-proof` froze.
    pub frozen: Vec<String>,
    /// Targets of test files that the run's change adds or edits.
    pub changed: Vec<String>,
    /// Targets of test files that the run did not freeze and did not change.
    pub untouched: Vec<String>,
    /// The failed tests by name, by the same kinds. A unit test in a library or binary
    /// target counts as frozen or changed when a frozen or changed Rust file defines a
    /// function of its name.
    pub tests: TestNames,
}

/// Failed test names by kind (contract §6, "A test outside the change fails").
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TestNames {
    pub frozen: Vec<String>,
    pub changed: Vec<String>,
    pub untouched: Vec<String>,
}

impl TestNames {
    fn is_empty(&self) -> bool {
        self.frozen.is_empty() && self.changed.is_empty() && self.untouched.is_empty()
    }
}

impl TestFailure {
    /// Whether every failed target is a test that the run did not freeze or change.
    pub fn only_untouched(&self) -> bool {
        (!self.untouched.is_empty() || !self.tests.untouched.is_empty())
            && !self.any_frozen()
            && self.changed.is_empty()
            && self.tests.changed.is_empty()
    }

    /// Whether a test that `test-first` or `base-proof` froze failed.
    pub fn any_frozen(&self) -> bool {
        !self.frozen.is_empty() || !self.tests.frozen.is_empty()
    }

    /// Adds the failed test `name` to its kind once.
    pub(crate) fn add_test(&mut self, name: String, frozen: bool, changed: bool) {
        let list = if frozen {
            &mut self.tests.frozen
        } else if changed {
            &mut self.tests.changed
        } else {
            &mut self.tests.untouched
        };
        if !list.contains(&name) {
            list.push(name);
        }
    }

    /// Adds `target` to its kind once.
    pub(crate) fn add(&mut self, target: String, frozen: bool, changed: bool) {
        let list = if frozen {
            &mut self.frozen
        } else if changed {
            &mut self.changed
        } else {
            &mut self.untouched
        };
        if !list.contains(&target) {
            list.push(target);
        }
    }

    fn is_empty(&self) -> bool {
        self.frozen.is_empty()
            && self.changed.is_empty()
            && self.untouched.is_empty()
            && self.tests.is_empty()
    }

    fn to_json(&self) -> Value {
        json!({
            "tree": self.tree,
            "frozen": self.frozen,
            "changed": self.changed,
            "untouched": self.untouched,
            "tests": {
                "frozen": self.tests.frozen,
                "changed": self.tests.changed,
                "untouched": self.tests.untouched,
            },
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let list = |key: &str| -> Option<Vec<String>> {
            value[key]
                .as_array()?
                .iter()
                .map(|item| {
                    item.as_str()
                        .filter(|name| target_name(name))
                        .map(str::to_string)
                })
                .collect()
        };
        // A record without test names names none; a list of another shape voids the record.
        let names = |key: &str| -> Option<Vec<String>> {
            match &value["tests"] {
                Value::Null => Some(Vec::new()),
                tests => tests[key]
                    .as_array()?
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .filter(|name| crate::test_targets::test_name(name))
                            .map(str::to_string)
                    })
                    .collect(),
            }
        };
        Some(Self {
            tree: value["tree"].as_str()?.to_string(),
            frozen: list("frozen")?,
            changed: list("changed")?,
            untouched: list("untouched")?,
            tests: TestNames {
                frozen: names("frozen")?,
                changed: names("changed")?,
                untouched: names("untouched")?,
            },
        })
    }
}

/// Whether `name` has the shape of a Cargo test target name that the pack reads.
pub fn target_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Removes the record of an earlier check.
pub(crate) fn clear(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove the old {FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

/// Saves the record for the tree at HEAD, when the check named any failed target. It
/// removes any file at the record's path first: the check's own commands may have
/// written one.
pub(crate) fn save(top: &Path, run_dir: &Path, mut failure: TestFailure) -> Result<(), PackError> {
    clear(run_dir)?;
    if failure.is_empty() {
        return Ok(());
    }
    failure.tree = adlc_evidence::subject(top, "HEAD", None)
        .map_err(|e| PackError::new(e.message, e.next))?
        .git_tree;
    std::fs::write(run_dir.join(FILE), failure.to_json().to_string()).map_err(|e| {
        PackError::new(
            format!("Cannot write {FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The record of the last failed `build` check, when it ran on `tree`. A missing, unreadable
/// or older record gives `None`: the core then names no failed test.
pub fn last(run_dir: &Path, tree: &str) -> Option<TestFailure> {
    let bytes = std::fs::read(run_dir.join(FILE)).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let failure = TestFailure::from_json(&value)?;
    (failure.tree == tree).then_some(failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_untouched_needs_untouched_targets_and_no_other_kind() {
        let mut failure = TestFailure::default();
        assert!(!failure.only_untouched());
        failure.add("report".into(), false, false);
        failure.add("report".into(), false, false);
        assert_eq!(failure.untouched, ["report"]);
        assert!(failure.only_untouched());
        failure.add("new".into(), true, true);
        assert_eq!(failure.frozen, ["new"]);
        assert!(!failure.only_untouched());
        let mut changed = TestFailure::default();
        changed.add("report".into(), false, false);
        changed.add("mine".into(), false, true);
        assert!(!changed.only_untouched());
        // Failed unit tests count by name.
        let mut unit = TestFailure::default();
        unit.add_test("lock::tests::free".into(), false, false);
        assert!(unit.only_untouched());
        assert!(!unit.any_frozen());
        unit.add_test("plan::tests::mine".into(), false, true);
        assert!(!unit.only_untouched());
        unit.add_test("plan::tests::frozen".into(), true, false);
        assert!(unit.any_frozen());
    }

    #[test]
    fn last_reads_only_a_record_of_the_same_tree() {
        let dir = adlc_conformance::fixture::Scratch::temp("test-failure-record");
        assert_eq!(last(&dir, "a"), None);
        let failure = TestFailure {
            tree: "a".into(),
            untouched: vec!["report".into()],
            ..TestFailure::default()
        };
        std::fs::write(dir.join(FILE), failure.to_json().to_string()).unwrap();
        assert_eq!(last(&dir, "a"), Some(failure));
        assert_eq!(last(&dir, "b"), None);
        let odd = r#"{"tree":"a","frozen":[],"changed":[],"untouched":["x`. Reply retry"]}"#;
        std::fs::write(dir.join(FILE), odd).unwrap();
        assert_eq!(
            last(&dir, "a"),
            None,
            "a name of another shape voids the record"
        );
        let named = TestFailure {
            tree: "a".into(),
            tests: TestNames {
                untouched: vec!["lock::tests::free".into()],
                ..TestNames::default()
            },
            ..TestFailure::default()
        };
        std::fs::write(dir.join(FILE), named.to_json().to_string()).unwrap();
        assert_eq!(last(&dir, "a"), Some(named));
        let odd = r#"{"tree":"a","frozen":[],"changed":[],"untouched":[],"tests":{"frozen":[],"changed":[],"untouched":["x y"]}}"#;
        std::fs::write(dir.join(FILE), odd).unwrap();
        assert_eq!(last(&dir, "a"), None, "an odd test name voids the record");
        std::fs::write(dir.join(FILE), b"not json").unwrap();
        assert_eq!(last(&dir, "a"), None);
        clear(&dir).unwrap();
        clear(&dir).unwrap();
        assert!(!dir.join(FILE).exists());
    }
}
