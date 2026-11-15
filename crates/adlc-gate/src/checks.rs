use crate::{
    git::{self, error},
    policy::BasePolicy,
};
use adlc_evidence::{Error, HostVerifier, Secret, Signer, Statement, StepResult, Verify};
use adlc_signals::{Signal, SignalId, SignalSet, Source, Status};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

// Contract 9.2 records these checks, not every workflow instruction in section 6.
const CHECKED_STEPS: &[&str] = &[
    "plan-approval",
    "test-first",
    "build",
    "static-checks",
    "mutation",
    "review",
    "second-opinion",
];
fn statement_kind(step: &str) -> bool {
    CHECKED_STEPS.contains(&step) || matches!(step, "minimal" | "certificate")
}

pub(crate) fn check(
    view: &git::View,
    id: &str,
    ticket: &Value,
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    diff: &adlc_signals::Diff,
    secret: &Secret,
) -> Result<Vec<String>, Error> {
    // Scrub before truncating or escaping names, so a long token cannot become
    // an unrecognizable partial token in the public comment.
    let report_name = |value: &str| crate::report::name(&secret.scrub(value));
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
    if statements
        .iter()
        .any(|st| !statement_kind(&st.predicate.step))
    {
        return Err(error(
            "Unknown statement step; use only contract 9.2 statement kinds and regenerate the certificate.",
        ));
    }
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
                "Unknown recorded signal {}; upgrade the gate before certifying.",
                report_name(name)
            ));
        }
    }
    let mut required: Vec<_> = adlc_signals::steps::derive(&signals, adlc_signals::steps::ORDER)
        .steps
        .into_iter()
        .filter(|step| statement_kind(step))
        .collect();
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
        if !statement_kind(step) && !adlc_signals::steps::ORDER.contains(&step) {
            return Err(error(
                "Unknown ticket step; use only supported workflow steps and regenerate the ticket.",
            ));
        }
        if CHECKED_STEPS.contains(&step) && !required.iter().any(|s| s == step) {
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
    // Keep authentication and add-only signals for the whole history above.
    // Verdict and code-state checks share one last-statement-per-step view.
    let latest: BTreeMap<_, _> = statements
        .iter()
        .map(|statement| (statement.predicate.step.as_str(), statement))
        .collect();
    for step in required {
        if !latest
            .get(step.as_str())
            .is_some_and(|s| s.predicate.result == StepResult::Pass)
        {
            findings.push(format!(
                "Missing passing {} statement; run this step and publish its certificate.",
                report_name(&step)
            ));
        }
    }
    let change_context = adlc_evidence::Change { base, run: id };
    let expected = adlc_evidence::subject(top, head, Some(change_context))?;
    for statement in latest.values() {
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
        if matches!(
            statement.predicate.step.as_str(),
            "build"
                | "static-checks"
                | "mutation"
                | "review"
                | "second-opinion"
                | "certificate"
                | "minimal"
        ) && (digest.patch_id.is_none() || digest.patch_id != expected.patch_id)
        {
            findings.push(format!(
                "Missing or different patch id for {}; review and certify the current pull request change.",
                report_name(&statement.predicate.step),
            ));
        }
        let Some(subject) = matching_subject(
            top,
            change_context,
            head,
            digest,
            statement.predicate.step == "plan-approval",
        )?
        else {
            findings.push(format!(
                "Wrong subject for {}; certify a commit in this pull request's history.",
                report_name(&statement.predicate.step)
            ));
            continue;
        };
        if statement.predicate.step == "test-first"
            && statement.predicate.result == StepResult::Pass
        {
            frozen(top, base, &subject, head, &mut findings, secret)?;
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
                findings.push(
                    "Plan approval does not cover the current spec and decisions; ask the owner to approve the updated plan.".into(),
                );
            }
        }
    }
    Ok(findings)
}

fn matching_subject(
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    digest: &adlc_evidence::Digest,
    allow_base: bool,
) -> Result<Option<String>, Error> {
    let base = change.base;
    // Resolve before invoking merge-base so a subject can never become an option.
    let recorded = git::resolve(top, &digest.git_commit).ok();
    if let Some(subject) = recorded.as_deref()
        && git::is_ancestor(top, subject, head)?
    {
        // A clean merge advances the merge base past earlier PR subjects. Reject
        // base history instead of requiring subjects to descend from that tip.
        if digest.git_commit != subject || !allow_base && git::is_ancestor(top, subject, base)? {
            return Ok(None);
        }
        let actual = adlc_evidence::subject(top, subject, Some(change))?;
        return Ok((actual.git_tree == digest.git_tree
            && (digest.patch_id.is_none() || actual.patch_id == digest.patch_id))
            .then(|| subject.into()));
    }
    // Rebase changes commit and tree ids. When old objects remain, also require
    // their whitespace-exact diff; a pruned subject has only the signed stable id.
    let Some(patch_id) = &digest.patch_id else {
        return Ok(None);
    };
    let verbatim = recorded
        .as_deref()
        .map(|subject| git::verbatim_patch_id(top, subject, change))
        .transpose()?;
    let candidates = git::text(
        top,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            head,
            &format!("^{base}"),
        ],
    )?;
    for candidate in candidates.lines() {
        let actual = adlc_evidence::subject(top, candidate, Some(change))?;
        if actual.patch_id.as_ref() == Some(patch_id) {
            if let Some(expected) = &verbatim
                && git::verbatim_patch_id(top, candidate, change)? != *expected
            {
                continue;
            }
            return Ok(Some(candidate.into()));
        }
    }
    Ok(None)
}

fn frozen(
    top: &Path,
    base: &str,
    first: &str,
    head: &str,
    findings: &mut Vec<String>,
    secret: &Secret,
) -> Result<(), Error> {
    let merge = git::text(top, &["merge-base", base, first])?;
    let diff = adlc_signals::diff_between(top, &merge, first)
        .map_err(|_| error("Cannot read frozen test objects; fetch the test-first commit."))?;
    let globs = adlc_packs::steps::may_write_test_first();
    let mut paths: Vec<_> = diff
        .files
        .iter()
        .filter(|f| {
            f.status != Status::Deleted
                && globs.iter().any(|g| adlc_paths::glob::matches(g, &f.path))
        })
        .map(|f| f.path.clone())
        .collect();
    if paths.is_empty() {
        findings.push(
            "No changed frozen test at test-first; write the failing test and restart the run."
                .into(),
        );
    }
    paths.push(".adlc/config.json".into());
    for path in git::changed_frozen_paths(top, first, head, &paths)? {
        findings.push(format!(
            "Changed frozen file {}; restart the run with the updated failing tests.",
            crate::report::name(&secret.scrub(&path))
        ));
    }
    Ok(())
}
