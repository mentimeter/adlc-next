//! A flaky pass at `build`, `static-checks` or `base-proof`: a test command failed, then a
//! rerun of only the failed tests passed, or for `base-proof` a whole rerun after that also
//! passed (contract §6, §11.1). Shared by the core, the review packet and the gate.
use crate::{Error, EvidenceRef};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The schema of the `flaky-test` evidence on a `build`, `static-checks` or `base-proof`
/// statement.
pub const FLAKY_SCHEMA: &str = "adlc.flaky-test/1";
/// The evidence name of a flaky pass.
pub const FLAKY_EVIDENCE: &str = "flaky-test";
/// The most bytes of each log that the record keeps, taken from the end of the log.
pub const FLAKY_LOG_BYTES: usize = 64 * 1024;

/// The flaky passes of one test run at `build`, in command order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlakyEvidence {
    pub schema: String,
    /// The step whose check ran the tests: `build`, `static-checks` or `base-proof`.
    pub step: String,
    /// The statement's checked tree.
    pub tree: String,
    pub reruns: Vec<FlakyRerun>,
}

/// One test command that failed and then passed on its single rerun.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlakyRerun {
    /// The selected test command as configured.
    pub command: String,
    /// The exit code of the first run.
    pub exit: i32,
    /// The failed test targets that the runner reported, sorted and unique.
    pub failed: Vec<String>,
    /// The command that reran only the failed test files.
    pub rerun: String,
    /// The end of the first run's log.
    pub first_log: String,
    /// The end of the rerun's log.
    pub rerun_log: String,
}

impl FlakyEvidence {
    /// Problems with the record itself.
    pub fn shape_problem(&self) -> Option<&'static str> {
        if self.schema != FLAKY_SCHEMA {
            Some("it has an unknown schema")
        } else if !matches!(self.step.as_str(), "build" | "static-checks" | "base-proof") {
            Some("it names a step that does not run the test command")
        } else if self.reruns.is_empty() {
            Some("it names no rerun")
        } else if self.reruns.iter().any(|rerun| {
            rerun.exit == 0
                || rerun.command.trim().is_empty()
                || rerun.rerun.trim().is_empty()
                || rerun.failed.is_empty()
                || !rerun.failed.windows(2).all(|pair| pair[0] < pair[1])
                || rerun.first_log.len() > FLAKY_LOG_BYTES
                || rerun.rerun_log.len() > FLAKY_LOG_BYTES
        }) {
            Some("it has a rerun without a failed first run, failed tests or commands")
        } else {
            None
        }
    }
}

/// The end of `bytes` as text, at most [`FLAKY_LOG_BYTES`] long.
pub fn flaky_log(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut start = text.len().saturating_sub(FLAKY_LOG_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
}

/// The bytes of a run's raw evidence entry from the local evidence ref. `None` when
/// the ref or the entry is missing. The bytes must match the entry's digest.
pub fn read_evidence(
    repo: &Path,
    ticket: &str,
    entry: &EvidenceRef,
) -> Result<Option<Vec<u8>>, Error> {
    let Some(hex) = entry.digest.strip_prefix("sha256:").filter(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) else {
        return Ok(None);
    };
    let reference =
        crate::git::reference(&format!("evidence/{}", crate::sha::shard(ticket)), ticket)?;
    let Some(commit) = crate::git::resolve(repo, &reference)? else {
        return Ok(None);
    };
    let out = crate::git::output(
        repo,
        &["cat-file", "blob", &format!("{commit}:sha256/{hex}")],
        &[],
    )?;
    if !out.status.success() || crate::sha::hex(&out.stdout) != hex {
        return Ok(None);
    }
    Ok(Some(out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> FlakyEvidence {
        FlakyEvidence {
            schema: FLAKY_SCHEMA.into(),
            step: "build".into(),
            tree: "a".repeat(40),
            reruns: vec![FlakyRerun {
                command: "cargo test --no-fail-fast".into(),
                exit: 101,
                failed: vec!["slow".into()],
                rerun: "cargo test --no-fail-fast --test slow".into(),
                first_log: "first".into(),
                rerun_log: "second".into(),
            }],
        }
    }

    #[test]
    fn shape_problem_refuses_records_that_are_not_a_flaky_pass() {
        assert_eq!(record().shape_problem(), None);
        let mut passed_first = record();
        passed_first.reruns[0].exit = 0;
        let mut no_failed = record();
        no_failed.reruns[0].failed.clear();
        let mut unsorted = record();
        unsorted.reruns[0].failed = vec!["b".into(), "a".into()];
        let mut other_step = record();
        other_step.step = "mutation".into();
        let mut none = record();
        none.reruns.clear();
        for bad in [passed_first, no_failed, unsorted, other_step, none] {
            assert!(bad.shape_problem().is_some(), "{bad:?}");
        }
        let mut base_proof = record();
        base_proof.step = "base-proof".into();
        assert_eq!(base_proof.shape_problem(), None);
    }

    #[test]
    fn flaky_log_keeps_the_end_on_a_char_boundary() {
        let mut bytes = "é".repeat(FLAKY_LOG_BYTES).into_bytes();
        bytes.extend_from_slice(b"end");
        let log = flaky_log(&bytes);
        assert!(log.len() <= FLAKY_LOG_BYTES);
        assert!(log.ends_with("end"));
        assert_eq!(flaky_log(b"short"), "short");
    }
}
