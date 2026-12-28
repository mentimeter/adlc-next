//! Frozen tests that `build` did not prove to run: the test command passed, and ADLC
//! had no results that name the frozen test files (contract §10, §11.1). The gate comment
//! names them. They do not fail the gate.
use crate::{checks, git, matrix::Unproven, report};
use adlc_evidence::{Secret, Statement, StepResult, UNPROVEN_EVIDENCE, UnprovenTests};
use std::path::Path;

/// The most frozen test files that one comment line names.
const FILES: usize = 10;

/// One record per passing `build` or `static-checks` statement that records unproven
/// frozen tests, in chain order, with its plain-text line. Evidence that does not match its
/// statement is a finding.
pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    redactor: &Secret,
    findings: &mut Vec<String>,
) -> Vec<Unproven> {
    let mut lines = Vec::new();
    for statement in statements {
        let step = statement.predicate.step.as_str();
        if !matches!(step, "build" | "static-checks")
            || statement.predicate.result != StepResult::Pass
            || !statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == UNPROVEN_EVIDENCE)
        {
            continue;
        }
        match evidence(reader, top, run, statement) {
            Ok(record) => lines.push(Unproven {
                step: record.step.clone(),
                files: record
                    .files
                    .iter()
                    .map(|file| redactor.scrub(file))
                    .collect(),
                line: describe(&record, redactor),
            }),
            Err(why) => findings.push(format!(
                "A passing {step} statement records tests of test-first that ADLC did not prove to run, but its unproven-tests evidence {why}; publish the run's original evidence ref, then retry verify."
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
) -> Result<UnprovenTests, &'static str> {
    let bytes = checks::evidence_blob(reader, top, run, statement, UNPROVEN_EVIDENCE)
        .ok_or("is missing or does not match the statement")?;
    let record: UnprovenTests = serde_json::from_slice(&bytes).map_err(|_| "is not readable")?;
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

/// The comment line for one record. Paths and commands are untrusted text.
fn describe(record: &UnprovenTests, redactor: &Secret) -> String {
    let files: Vec<String> = record
        .files
        .iter()
        .take(FILES)
        .map(|file| report::name(&redactor.scrub(file)))
        .collect();
    let more = match record.files.len().saturating_sub(FILES) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let commands: Vec<String> = record
        .commands
        .iter()
        .map(|command| report::quoted(&redactor.scrub(command), 200))
        .collect();
    format!(
        "Tests of test-first not proven at {}: {} passed, but ADLC had no per-file results for {}{more}. Only the exit code shows that their tests ran.",
        record.step,
        commands.join(", "),
        files.join(", "),
    )
}
