//! Broad tests in CI: a statement that leaves the broad tests to CI needs each CI check
//! of the trusted base to pass on the pull request head (contract §10, "Broad tests in
//! CI"). The names come from the trusted base, never from the run.
use crate::{comment::Comments, report};
use adlc_evidence::{BROAD_TESTS_EVIDENCE, Secret, Statement, StepResult};

/// Whether a passing `build`, `static-checks` or `certificate` statement records that CI
/// runs the broad tests.
pub(crate) fn deferred(statements: &[Statement]) -> bool {
    statements.iter().any(|statement| {
        matches!(
            statement.predicate.step.as_str(),
            "build" | "static-checks" | "certificate"
        ) && statement.predicate.result == StepResult::Pass
            && statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == BROAD_TESTS_EVIDENCE)
    })
}

/// One finding for each CI check of `required` that did not pass on `head`. With no
/// `required` list on the trusted base, the deferral itself is a finding.
pub(crate) fn check(
    required: Option<&[String]>,
    comments: &dyn Comments,
    head: &str,
    secret: &Secret,
) -> Vec<String> {
    let Some(required) = required else {
        return vec![
            "A statement left the broad tests to CI, but the trusted base config does not set test.broadTests to \"ci\" with test.ciChecks; set both on the base branch, or run the build again with the broad tests locally."
                .into(),
        ];
    };
    let short = &head[..head.len().min(12)];
    let mut findings = Vec::new();
    for name in required {
        let shown = report::name(&secret.scrub(name));
        let problem = match comments.check_run(head, name) {
            Ok(Some(run))
                if run.status == "completed" && run.conclusion.as_deref() == Some("success") =>
            {
                continue;
            }
            Ok(Some(run)) if run.status != "completed" => format!(
                "is {} on the pull request head {short}; wait for it to pass, then rerun verify",
                report::name(&secret.scrub(&run.status))
            ),
            Ok(Some(run)) => format!(
                "ended with {} on the pull request head {short}; fix the broad tests, push, then rerun verify after the check passes",
                report::name(&secret.scrub(run.conclusion.as_deref().unwrap_or("no conclusion")))
            ),
            Ok(None) => format!(
                "has not run on the pull request head {short}; run the check on that commit, then rerun verify after it passes"
            ),
            Err(e) => format!(
                "could not be read: {} {}",
                secret.scrub(&e.message),
                secret.scrub(&e.next)
            ),
        };
        findings.push(format!(
            "The run left the broad tests to CI, and the CI check {shown} {problem}."
        ));
    }
    findings
}
