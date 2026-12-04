//! Frozen tests that `build` did not prove to run: the test command passed, and the core
//! had no results that name the frozen test files (contract §11.1, "Frozen tests that the
//! core did not prove"). Shared by the core, the review packet and the gate.
use serde::{Deserialize, Serialize};

/// The schema of the `unproven-tests` evidence on a `build` or `static-checks` statement.
pub const UNPROVEN_SCHEMA: &str = "adlc.unproven-tests/1";
/// The evidence name of frozen tests that the core did not prove to run.
pub const UNPROVEN_EVIDENCE: &str = "unproven-tests";

/// The frozen test files of one test run that only the exit code covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnprovenTests {
    pub schema: String,
    /// The step whose check ran the tests: `build` or `static-checks`.
    pub step: String,
    /// The git tree that the test commands ran on.
    pub tree: String,
    /// The frozen test files, sorted and unique, as paths from the repository top.
    pub files: Vec<String>,
    /// The test commands that cover those files, in run order.
    pub commands: Vec<String>,
}

impl UnprovenTests {
    /// Problems with the record itself.
    pub fn shape_problem(&self) -> Option<&'static str> {
        if self.schema != UNPROVEN_SCHEMA {
            Some("it has an unknown schema")
        } else if !matches!(self.step.as_str(), "build" | "static-checks") {
            Some("it names a step that does not run the test command")
        } else if self.files.is_empty()
            || self.files.iter().any(|file| file.trim().is_empty())
            || !self.files.windows(2).all(|pair| pair[0] < pair[1])
        {
            Some("it names no test file, or its test files are not sorted and unique")
        } else if self.commands.is_empty()
            || self
                .commands
                .iter()
                .any(|command| command.trim().is_empty())
        {
            Some("it names no test command")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> UnprovenTests {
        UnprovenTests {
            schema: UNPROVEN_SCHEMA.into(),
            step: "build".into(),
            tree: "a".repeat(40),
            files: vec!["src/a.test.ts".into(), "src/b.test.ts".into()],
            commands: vec!["node scripts/test.mjs".into()],
        }
    }

    #[test]
    fn shape_problem_refuses_records_that_name_no_unproven_test() {
        assert_eq!(record().shape_problem(), None);
        let mut other_schema = record();
        other_schema.schema = "adlc.unproven-tests/0".into();
        let mut other_step = record();
        other_step.step = "mutation".into();
        let mut no_file = record();
        no_file.files.clear();
        let mut unsorted = record();
        unsorted.files.reverse();
        let mut repeated = record();
        repeated.files[1] = repeated.files[0].clone();
        let mut no_command = record();
        no_command.commands.clear();
        let mut blank_command = record();
        blank_command.commands[0] = " ".into();
        for bad in [
            other_schema,
            other_step,
            no_file,
            unsorted,
            repeated,
            no_command,
            blank_command,
        ] {
            assert!(bad.shape_problem().is_some(), "{bad:?}");
        }
    }

    #[test]
    fn the_record_refuses_an_unknown_field() {
        let mut value = serde_json::to_value(record()).unwrap();
        value["extra"] = serde_json::json!(true);
        assert!(serde_json::from_value::<UnprovenTests>(value).is_err());
    }
}
