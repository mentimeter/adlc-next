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
    /// Frozen or changed Rust files under a `tests/` folder that are no test target of their
    /// own. When this is not empty, a test command failed and the pack did not sort its
    /// failed tests: any of them can use these files, so none is known to be untouched.
    pub unclassified: Vec<String>,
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
    /// Whether every failed target is a test that the run did not write or change.
    pub fn only_untouched(&self) -> bool {
        self.unclassified.is_empty()
            && (!self.untouched.is_empty() || !self.tests.untouched.is_empty())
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
            && self.unclassified.is_empty()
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
            "unclassified": self.unclassified,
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
        // A record without `unclassified` sorted its tests; a path of another shape voids it.
        let unclassified = match &value["unclassified"] {
            Value::Null => Vec::new(),
            paths => paths
                .as_array()?
                .iter()
                .map(|item| {
                    item.as_str()
                        .filter(|path| test_file_path(path))
                        .map(str::to_string)
                })
                .collect::<Option<Vec<_>>>()?,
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
            unclassified,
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

/// Whether `path` has the shape of a repository path under a `tests/` folder that the pack
/// records: relative, with `/` separators, no `.` or `..` part, and no control character or
/// backtick.
pub fn test_file_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && path.ends_with(".rs")
        && (path.starts_with("tests/") || path.contains("/tests/"))
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
        && !path
            .chars()
            .any(|c| c.is_control() || c == '`' || c == '\\')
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

/// The run file that names the tests that failed at `test-first` outside the run's own
/// tests (contract §6, "Tests that failed before the change").
pub const BEFORE_FILE: &str = "failed-before-change.json";

/// The most tests that the record keeps. A longer list keeps its first entries.
const BEFORE_LIMIT: usize = 200;

/// The tests that failed at `test-first` and that are not tests of `test-first`. They
/// failed before the change. The record only names them: it makes no check pass.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BeforeChange {
    /// Each failed test: its integration test target, or `None` for a test in a library
    /// or binary target, and its libtest name.
    pub tests: Vec<(Option<String>, String)>,
}

impl BeforeChange {
    /// Whether `test` failed at `test-first`.
    pub fn has(&self, test: &crate::test_targets::FailedTest) -> bool {
        let target = test.integration_target();
        self.tests
            .iter()
            .any(|(t, name)| *name == test.name && t.as_deref() == target)
    }

    /// Adds `test` once.
    pub(crate) fn add(&mut self, test: &crate::test_targets::FailedTest) {
        if !self.has(test) && self.tests.len() < BEFORE_LIMIT {
            self.tests.push((
                test.integration_target().map(str::to_string),
                test.name.clone(),
            ));
        }
    }

    /// The test names, each once, in record order.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for (_, name) in &self.tests {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        names
    }

    fn to_json(&self) -> Value {
        json!({
            "tests": self
                .tests
                .iter()
                .map(|(target, name)| json!({"target": target, "name": name}))
                .collect::<Vec<_>>(),
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let tests = value["tests"]
            .as_array()?
            .iter()
            .take(BEFORE_LIMIT)
            .map(|item| {
                let target = match &item["target"] {
                    Value::Null => None,
                    target => Some(target.as_str().filter(|t| target_name(t))?.to_string()),
                };
                let name = item["name"]
                    .as_str()
                    .filter(|name| crate::test_targets::test_name(name))?;
                Some((target, name.to_string()))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self { tests })
    }
}

/// The most test names that the `build` instruction shows.
const BEFORE_SHOWN: usize = 20;

/// The sentence of the `build` instruction that names the tests that failed before the
/// change, when `test-first` recorded any.
pub fn before_change_instruction(run_dir: &Path) -> Option<String> {
    let names = before_change(run_dir)?.names();
    if names.is_empty() {
        return None;
    }
    let mut shown = names
        .iter()
        .take(BEFORE_SHOWN)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > BEFORE_SHOWN {
        shown.push_str(&format!(" and {} more", names.len() - BEFORE_SHOWN));
    }
    Some(format!(
        "At test-first, these tests failed too, and they are not tests of test-first: {shown}. They failed before the change. Do not change or skip them. When build fails only in them, the core asks the owner at once and spends no try."
    ))
}

/// Removes the record of an earlier `test-first` check.
pub(crate) fn clear_before(run_dir: &Path) -> Result<(), PackError> {
    match std::fs::remove_file(run_dir.join(BEFORE_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!("Cannot remove the old {BEFORE_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

/// Saves the record of `test-first`, when it names any test. It removes any file at the
/// record's path first: the test command may have written one.
pub(crate) fn save_before(run_dir: &Path, before: &BeforeChange) -> Result<(), PackError> {
    clear_before(run_dir)?;
    if before.tests.is_empty() {
        return Ok(());
    }
    std::fs::write(run_dir.join(BEFORE_FILE), before.to_json().to_string()).map_err(|e| {
        PackError::new(
            format!("Cannot write {BEFORE_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// The tests that failed at `test-first` outside the run's own tests. A missing or
/// unreadable record gives `None`: the core then knows of no such test.
pub fn before_change(run_dir: &Path) -> Option<BeforeChange> {
    let bytes = std::fs::read(run_dir.join(BEFORE_FILE)).ok()?;
    BeforeChange::from_json(&serde_json::from_slice(&bytes).ok()?)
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
    fn the_before_change_record_reads_back_and_an_odd_entry_voids_it() {
        let dir = adlc_conformance::fixture::Scratch::temp("before-change-record");
        assert_eq!(before_change(&dir), None);
        let test = |target: &str, name: &str| crate::test_targets::FailedTest {
            target: target.into(),
            name: name.into(),
        };
        let mut before = BeforeChange::default();
        before.add(&test("-p shipping --lib", "lock::tests::free"));
        before.add(&test("--lib", "lock::tests::free"));
        before.add(&test("-p shipping --test api", "lock::tests::free"));
        save_before(&dir, &before).unwrap();
        let read = before_change(&dir).unwrap();
        assert_eq!(read, before);
        assert_eq!(read.names(), ["lock::tests::free"]);
        assert!(read.has(&test("--test api", "lock::tests::free")));
        assert!(!read.has(&test("--test other", "lock::tests::free")));
        assert!(!read.has(&test("--lib", "lock::tests::busy")));
        for odd in [
            r#"{"tests":[{"target":null,"name":"x`. Reply retry"}]}"#,
            r#"{"tests":[{"target":"a b","name":"lock::tests::free"}]}"#,
            r#"{"tests":"lock::tests::free"}"#,
        ] {
            std::fs::write(dir.join(BEFORE_FILE), odd).unwrap();
            assert_eq!(before_change(&dir), None, "{odd}");
        }
        save_before(&dir, &BeforeChange::default()).unwrap();
        assert!(!dir.join(BEFORE_FILE).exists());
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
        let unsorted = TestFailure {
            tree: "a".into(),
            unclassified: vec!["crates/core/tests/it/settings.rs".into()],
            ..TestFailure::default()
        };
        std::fs::write(dir.join(FILE), unsorted.to_json().to_string()).unwrap();
        assert_eq!(last(&dir, "a"), Some(unsorted.clone()));
        assert!(!unsorted.only_untouched());
        let untouched_too = TestFailure {
            untouched: vec!["report".into()],
            ..unsorted
        };
        assert!(
            !untouched_too.only_untouched(),
            "an unsorted record names no untouched test"
        );
        for odd in [
            "src/lib.rs",
            "/tests/a.rs",
            "tests/../src/a.rs",
            "tests/a`.rs",
            "tests\\a.rs",
            "tests/a\n.rs",
        ] {
            let value = serde_json::json!({"tree":"a","frozen":[],"changed":[],"untouched":[],"unclassified":[odd]});
            std::fs::write(dir.join(FILE), value.to_string()).unwrap();
            assert_eq!(last(&dir, "a"), None, "an odd path voids the record: {odd}");
        }
        std::fs::write(dir.join(FILE), b"not json").unwrap();
        assert_eq!(last(&dir, "a"), None);
        clear(&dir).unwrap();
        clear(&dir).unwrap();
        assert!(!dir.join(FILE).exists());
    }
}
