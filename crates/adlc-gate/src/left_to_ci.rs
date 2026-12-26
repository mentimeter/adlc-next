//! Test commands that a step left to CI: the gate names them as a warning when it verifies
//! a certificate that records them (contract §9, "Broad tests in CI").
use crate::{checks, git};
use adlc_evidence::{LEFT_TO_CI_EVIDENCE, Statement};
use std::path::Path;

/// The warning line for the certificate's `left-to-ci` evidence, or `None` when no test
/// command was left to CI. The entry is a warning; it does not change the verdict.
pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    statements: &[Statement],
) -> Option<String> {
    let certificate = statements
        .iter()
        .rev()
        .find(|statement| statement.predicate.step == "certificate")?;
    if !certificate
        .predicate
        .evidence
        .iter()
        .any(|entry| entry.name == LEFT_TO_CI_EVIDENCE)
    {
        return None;
    }
    let bytes = checks::evidence_blob(reader, top, run, certificate, LEFT_TO_CI_EVIDENCE)?;
    let record: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let commands = adlc_packs::test_command_guard::left_to_ci_commands(&record).ok()?;
    if commands.is_empty() {
        return None;
    }
    let tree = certificate
        .subject
        .iter()
        .find(|subject| subject.name == "change")
        .map(|subject| subject.digest.git_tree.as_str());
    if record["tree"].as_str() != tree {
        return None;
    }
    let lines: Vec<String> = commands
        .iter()
        .map(adlc_packs::test_command_guard::left_to_ci_line)
        .collect();
    Some(format!("Tests left to CI: {}", lines.join(" ")))
}
