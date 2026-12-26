//! Flaky passes at `build`, `static-checks` and `base-proof`: a test command failed, then a
//! rerun passed (contract §6, §10). The gate comment names each one.
use crate::{checks, git, report};
use adlc_evidence::{FLAKY_EVIDENCE, FlakyEvidence, Secret, Statement, StepResult};
use std::path::Path;

/// One comment line per flaky pass of a passing `build`, `static-checks` or `base-proof`
/// statement, in chain order. Evidence that does not match its statement is a finding.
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
        let step = statement.predicate.step.as_str();
        if !matches!(step, "build" | "static-checks" | "base-proof")
            || statement.predicate.result != StepResult::Pass
            || !statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == FLAKY_EVIDENCE)
        {
            continue;
        }
        match evidence(reader, top, run, statement) {
            Ok(record) => lines.extend(describe(&record, redactor)),
            Err(why) => findings.push(format!(
                "A passing {step} statement records a flaky pass, but its flaky-test evidence {why}; publish the run's original evidence ref, then retry verify."
            )),
        }
    }
    lines
}

fn evidence(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statement: &Statement,
) -> Result<FlakyEvidence, &'static str> {
    let bytes = checks::evidence_blob(reader, top, run, statement, FLAKY_EVIDENCE)
        .ok_or("is missing or does not match the statement")?;
    let record: FlakyEvidence = serde_json::from_slice(&bytes).map_err(|_| "is not readable")?;
    if let Some(problem) = record.shape_problem() {
        return Err(problem);
    }
    let [change] = statement.subject.as_slice() else {
        return Err("belongs to a statement without one change subject");
    };
    if record.step != statement.predicate.step || record.tree != change.digest.git_tree {
        return Err("names another step or tree than its statement");
    }
    Ok(record)
}

/// The comment lines for one record. Commands and test names are untrusted text.
fn describe(record: &FlakyEvidence, redactor: &Secret) -> Vec<String> {
    record
        .reruns
        .iter()
        .map(|rerun| {
            let failed: Vec<String> = rerun
                .failed
                .iter()
                .map(|target| report::name(&redactor.scrub(target)))
                .collect();
            format!(
                "Flaky pass at {}: {} failed in {}, then passed on one rerun of only the failed test files ({}). It spent no try.",
                record.step,
                failed.join(", "),
                report::quoted(&redactor.scrub(&rerun.command), 200),
                report::quoted(&redactor.scrub(&rerun.rerun), 200),
            )
        })
        .collect()
}
