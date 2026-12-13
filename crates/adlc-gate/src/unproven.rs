//! Frozen tests that `build` did not prove to run: the test command passed, and the core
//! had no results that name the frozen test files (contract §10, §11.1). The gate comment
//! names them. They do not fail the gate.
use crate::{checks, git, report};
use adlc_evidence::{Secret, Statement, StepResult, UNPROVEN_EVIDENCE, UnprovenTests};
use std::path::Path;

/// The most frozen test files that one comment line names.
const FILES: usize = 10;

/// One comment line per passing `build` or `static-checks` statement that records unproven
/// frozen tests, in chain order. Evidence that does not match its statement is a finding.
pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    secret: &Secret,
    findings: &mut Vec<String>,
) -> Vec<String> {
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
            Ok(record) => lines.push(describe(&record, secret)),
            Err(why) => findings.push(format!(
                "A passing {step} statement records tests of test-first that the core did not prove to run, but its unproven-tests evidence {why}; publish the run's original evidence ref, then retry verify."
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
fn describe(record: &UnprovenTests, secret: &Secret) -> String {
    let files: Vec<String> = record
        .files
        .iter()
        .take(FILES)
        .map(|file| report::name(&secret.scrub(file)))
        .collect();
    let more = match record.files.len().saturating_sub(FILES) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let commands: Vec<String> = record
        .commands
        .iter()
        .map(|command| report::quoted(&secret.scrub(command), 200))
        .collect();
    format!(
        "Tests of test-first not proven at {}: {} passed, but the core had no per-file results for {}{more}. Only the exit code shows that their tests ran.",
        record.step,
        commands.join(", "),
        files.join(", "),
    )
}
