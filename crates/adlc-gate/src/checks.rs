use crate::{
    git::{self, error},
    policy::BasePolicy,
};
use adlc_evidence::{Error, HostVerifier, Signer, Statement, StepResult, Verify};
use adlc_signals::{Signal, SignalId, SignalSet, Source};
use serde_json::Value;
use std::path::Path;

pub(crate) fn check(
    view: &git::View,
    id: &str,
    ticket: &Value,
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    diff: &adlc_signals::Diff,
) -> Result<Vec<String>, Error> {
    let top = view.path.as_path();
    let base = view.base.as_str();
    let head = view.head.as_str();
    let entries = adlc_evidence::read_chain(top, id)?;
    let statements: Vec<Statement> = entries
        .iter()
        .map(|(_, bytes)| {
            serde_json::from_slice(bytes)
                .map_err(|_| error("Invalid statement; restore the certificate ref."))
        })
        .collect::<Result<_, _>>()?;
    let mut findings = vec![];
    let rules = adlc_signals::diff_rules(diff, &policy.rules);
    let mut signals = SignalSet::default();
    signals.merge(rules.raised);
    for unsure in rules.undecided {
        signals.merge([Signal {
            id: unsure.id,
            from: Source::Diff,
            reason: "Uncertain diff: added without a model call".into(),
        }]);
    }
    let recorded = ticket["signals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["id"].as_str())
        .chain(
            statements
                .iter()
                .flat_map(|s| s.predicate.signals.iter().map(String::as_str)),
        );
    for name in recorded {
        if let Some(id) = SignalId::parse(name) {
            signals.merge([Signal {
                id,
                from: Source::Request,
                reason: "Recorded signal".into(),
            }]);
        } else {
            findings.push(format!(
                "Unknown recorded signal {name}; upgrade the gate before certifying."
            ));
        }
    }
    let mut required = adlc_signals::steps::derive(&signals, adlc_signals::steps::ORDER).steps;
    if !required.iter().any(|s| s == "minimal") {
        required.push("certificate".into());
    }
    // Recorded requirements can add checks, never remove the base-derived ones.
    for step in ticket["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !required.iter().any(|s| s == step) {
            required.push(step.into());
        }
    }
    let verification = match (&policy.signing.signer, &policy.signing.domain) {
        (Signer::Git, Some(domain)) => Verify::Host(host, domain),
        (Signer::Git, None)
            if entries
                .iter()
                .any(|(sha, _)| adlc_evidence::has_signature(top, sha).unwrap_or(true)) =>
        {
            return Err(error(
                "Set signing.emailDomain on the trusted base before verifying signed statements.",
            ));
        }
        _ => Verify::Unsigned,
    };
    let report = adlc_evidence::check_chain(top, id, &verification)?;
    if report.signatures.summary != "certified" {
        findings.push(format!(
            "Signatures: {}. Ask an allowed maintainer to certify every step.",
            report.signatures.summary
        ));
    }
    for step in required {
        if !statements
            .iter()
            .any(|s| s.predicate.step == step && s.predicate.result == StepResult::Pass)
        {
            findings.push(format!(
                "Missing passing {step} statement; run this step and publish its certificate."
            ));
        }
    }
    let expected = adlc_evidence::subject(top, head, Some(base))?;
    for statement in &statements {
        let changes: Vec<_> = statement
            .subject
            .iter()
            .filter(|s| s.name == "change")
            .collect();
        let [change] = changes.as_slice() else {
            findings.push(
                "Statement subject must name exactly one change; regenerate the statement.".into(),
            );
            continue;
        };
        let digest = &change.digest;
        // Resolve before invoking merge-base so a subject can never become an option.
        let subject=git::resolve(top,&digest.git_commit).map_err(|_|error("Statement subject commit is missing; fetch its objects or regenerate the certificate."))?;
        let ancestor = git::text(top, &["merge-base", &subject, head])?;
        let actual = adlc_evidence::subject(top, &subject, Some(base))?;
        if digest.git_commit != subject
            || ancestor != subject
            || actual.git_tree != digest.git_tree
            || digest.patch_id.is_some() && actual.patch_id != digest.patch_id
        {
            findings.push(format!(
                "Wrong subject for {}; certify the pull request's code.",
                statement.predicate.step
            ));
        }
        if matches!(statement.predicate.step.as_str(), "certificate" | "minimal")
            && digest.patch_id != expected.patch_id
        {
            findings.push("Closing patch id differs from the pull request; review and certify the current change.".into());
        }
        if statement.predicate.step == "test-first"
            && statement.predicate.result == StepResult::Pass
        {
            frozen(top, base, &subject, head, &mut findings)?;
        }
        if statement.predicate.step == "plan-approval"
            && statement.predicate.result == StepResult::Pass
        {
            let path = format!(".adlc/changes/{id}/spec.md");
            let bytes = git::file(top, head, &path)?
                .ok_or_else(|| error("Restore spec.md before checking plan approval."))?;
            let text =
                std::str::from_utf8(&bytes).map_err(|_| error("Fix spec.md: it must be UTF-8."))?;
            let spec = adlc_ticket::spec::parse(text).map_err(|_| {
                error("Fix the required headings in spec.md before checking plan approval.")
            })?;
            let covered =
                adlc_ticket::approval::covered(&spec, &adlc_ticket::ticket::decisions(ticket));
            if statement.predicate.evidence
                != [adlc_evidence::EvidenceRef {
                    name: "approved-plan".into(),
                    digest: covered.hash(),
                }]
            {
                findings.push("Plan approval does not cover the current spec and decisions; ask the owner to approve the updated plan.".into());
            }
        }
    }
    Ok(findings)
}
fn frozen(
    top: &Path,
    base: &str,
    first: &str,
    head: &str,
    findings: &mut Vec<String>,
) -> Result<(), Error> {
    let merge = git::text(top, &["merge-base", base, first])?;
    let diff = adlc_signals::diff_between(top, &merge, first)
        .map_err(|_| error("Cannot read frozen test objects; fetch the test-first commit."))?;
    let globs = adlc_packs::steps::may_write_test_first();
    let mut paths: Vec<_> = diff
        .files
        .iter()
        .filter(|f| f.new.is_some() && globs.iter().any(|g| adlc_paths::glob::matches(g, &f.path)))
        .map(|f| f.path.clone())
        .collect();
    if paths.is_empty() {
        findings.push(
            "No changed frozen test at test-first; write the failing test and restart the run."
                .into(),
        );
    }
    paths.push(".adlc/config.json".into());
    let history = git::text(
        top,
        &["rev-list", "--ancestry-path", &format!("{first}..{head}")],
    )?;
    let mut changed = std::collections::BTreeSet::new();
    for commit in history.lines() {
        let later = adlc_signals::diff_between(top, first, commit).map_err(|_| {
            error("Cannot compare frozen test objects; fetch the full head history.")
        })?;
        for path in &paths {
            // Compare modes and bytes, including transient edits later restored.
            if later.files.iter().any(|f| f.path == *path) {
                changed.insert(path.clone());
            }
        }
    }
    for path in changed {
        findings.push(format!(
            "Changed frozen file {path}; restart the run with the updated failing tests."
        ));
    }
    Ok(())
}
