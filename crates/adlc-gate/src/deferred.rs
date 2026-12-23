//! Slow Appendix checks that a passing build put off to the final tree (contract §6,
//! "`build`: slow checks at the end"). The latest passing build must leave none.
use crate::{checks, git};
use adlc_evidence::{Statement, StepResult};
use std::path::Path;

pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
    findings: &mut Vec<String>,
) {
    let mut pending: Vec<String> = Vec::new();
    for statement in statements {
        if statement.predicate.step != "build" || statement.predicate.result != StepResult::Pass {
            continue;
        }
        let Some(_entry) = statement
            .predicate
            .evidence
            .iter()
            .find(|entry| entry.name == "check-results")
        else {
            pending.clear();
            continue;
        };
        let Some(bytes) = checks::evidence_blob(reader, top, run, statement, "check-results")
        else {
            findings.push(
                "A passing build records deferred Appendix checks, but its check-results evidence is missing or does not match the statement; publish the run's original evidence ref, then retry verify."
                    .into(),
            );
            pending.clear();
            continue;
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            findings.push(
                "A passing build records deferred Appendix checks, but its check-results evidence is not readable; publish the run's original evidence ref, then retry verify."
                    .into(),
            );
            pending.clear();
            continue;
        };
        pending = value["deferred"]
            .as_array()
            .map(|deferred| {
                deferred
                    .iter()
                    .filter_map(|check| {
                        let number = check["check"].as_u64()?;
                        let command = check["command"].as_str().unwrap_or_default();
                        Some(format!("Check {number} (`{command}`)"))
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
    if !pending.is_empty() {
        findings.push(format!(
            "The latest passing build deferred Appendix checks that did not run on the final tree: {}. Run build again on the final tree before the pull request.",
            pending.join(", ")
        ));
    }
}
