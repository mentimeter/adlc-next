//! A passing `build` or `static-checks` that carries tests ADLC saw fail on the run base
//! (contract §6, "Tests that fail on the run base"). The gate stays green and names the tests
//! in a notice. Evidence that does not match its statement is a finding. A failing `mutation`
//! statement can carry the same record; it never makes mutation pass.
use crate::{checks, git, report};
use adlc_evidence::{
    KNOWN_BASE_FAILURES_EVIDENCE, KnownBaseFailures, Secret, Statement, StepResult,
};
use std::path::Path;

/// The most bytes of a `known-base-failures` record that the gate reads.
const RECORD_BYTES: usize = 1024 * 1024;
/// The most failed tests that one notice line names.
const NAMED_TESTS: usize = 10;

pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    redactor: &Secret,
    findings: &mut Vec<String>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for statement in statements {
        if statement.predicate.result != StepResult::Pass
            || !statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == KNOWN_BASE_FAILURES_EVIDENCE)
        {
            continue;
        }
        let bytes = checks::evidence_blob_up_to(
            reader,
            top,
            run,
            statement,
            KNOWN_BASE_FAILURES_EVIDENCE,
            RECORD_BYTES,
        );
        let record = bytes
            .ok()
            .and_then(|bytes| serde_json::from_slice::<KnownBaseFailures>(&bytes).ok());
        match record {
            Some(record) if record.matches_statement(statement) => {
                lines.push(describe(&record, redactor));
            }
            _ => findings.push(format!(
                "A passing build or static-checks statement records tests known to fail on the run base, but its `{}` evidence is missing, does not match its digest, or names another step or tree; publish the run's original evidence ref, then retry verify.",
                KNOWN_BASE_FAILURES_EVIDENCE,
            )),
        }
    }
    lines
}

fn describe(record: &KnownBaseFailures, redactor: &Secret) -> String {
    let mut tests: Vec<(&str, &str)> = Vec::new();
    for failure in record
        .commands
        .iter()
        .flat_map(|command| command.failures.iter())
    {
        let key = (failure.target.as_str(), failure.name.as_str());
        if !tests.contains(&key) {
            tests.push(key);
        }
    }
    tests.sort_unstable();
    let count = tests.len();
    let mut names: Vec<String> = tests
        .iter()
        .take(NAMED_TESTS)
        .map(|(_, name)| report::name(&redactor.scrub(name)))
        .collect();
    if count > NAMED_TESTS {
        names.push(format!("and {} more", count - NAMED_TESTS));
    }
    let base = record.base.get(..7).unwrap_or(&record.base);
    format!(
        "Step `{}` passed with a warning: {count} {} failed on the run base `{base}` earlier in this run and also failed at HEAD: {}. The CI of the pull request runs these tests again. The `{}` evidence lists each test.",
        record.step,
        if count == 1 { "test" } else { "tests" },
        names.join(", "),
        KNOWN_BASE_FAILURES_EVIDENCE,
    )
}
