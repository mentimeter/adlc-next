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
    "base-proof",
    "build",
    "static-checks",
    "mutation",
    "review",
    "second-opinion",
];
fn statement_kind(step: &str) -> bool {
    CHECKED_STEPS.contains(&step) || matches!(step, "minimal" | "certificate")
}

#[derive(Default)]
pub(crate) struct Checked {
    pub findings: Vec<String>,
    pub existing_work: Option<crate::report::ExistingWork>,
    pub express_approved: bool,
}

pub(crate) fn check(
    view: &git::View,
    id: &str,
    ticket: &Value,
    policy: &BasePolicy,
    host: &dyn HostVerifier,
    diff: &adlc_signals::Diff,
    secret: &Secret,
) -> Result<Checked, Error> {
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
            serde_json::from_slice(bytes).map_err(|_| {
                error(
                    "Invalid statement; restore the certificate ref.",
                    "Restore the certificate ref with valid statements, then retry verify.",
                )
            })
        })
        .collect::<Result<_, _>>()?;
    let eval = statements.first().is_some_and(|st| st.predicate.eval);
    let mut findings = vec![];
    if statements
        .iter()
        .any(|st| !statement_kind(&st.predicate.step))
    {
        return Err(error(
            "Unknown statement step; use only contract 9.2 statement kinds and regenerate the certificate.",
            "Use supported statement kinds and regenerate the certificate, then retry verify.",
        ));
    }
    let rules = adlc_signals::diff_rules(diff, &policy.rules);
    let mut signals = SignalSet::default();
    signals.merge(rules.raised);
    let packs = adlc_packs::manifest::builtin().map_err(|e| error(e.message, e.next))?;
    let is_test = |path: &str| packs.iter().any(|pack| pack.is_test(path));
    let manifests = git::text(top, &["merge-base", base, head])
        .ok()
        .and_then(|merge| adlc_signals::manifests(top, &merge, diff));
    signals.merge(adlc_signals::wide_change(
        diff,
        &policy.rules,
        &is_test,
        manifests.as_ref(),
    ));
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
    // The object is also a claim, even if its signal was removed from the ticket.
    if ticket.get("existingWork").is_some() {
        signals.merge([Signal {
            id: SignalId::ExistingWork,
            from: Source::Request,
            reason: "Recorded existing work".into(),
        }]);
    }
    let existing = signals.contains(SignalId::ExistingWork);
    if existing
        && statements
            .iter()
            .any(|st| st.predicate.step == "test-first")
    {
        findings.push("Existing work must not claim test-first; regenerate the chain with base-proof instead.".into());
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
                "Use supported workflow steps, regenerate the ticket, then retry verify.",
            ));
        }
        if CHECKED_STEPS.contains(&step)
            && !(existing && step == "test-first")
            && !required.iter().any(|s| s == step)
        {
            required.push(step.into());
        }
    }
    let verification = match (&policy.signing.signer, &policy.signing.domain) {
        _ if eval => Verify::Unsigned,
        (Signer::Git, Some(domain)) => Verify::Host(host, domain),
        (Signer::Git, None)
            if entries
                .iter()
                .any(|(sha, _)| adlc_evidence::has_signature(top, sha).unwrap_or(true)) =>
        {
            return Err(error(
                "Set signing.emailDomain on the trusted base before verifying signed statements.",
                git::HISTORY_NEXT,
            ));
        }
        _ => Verify::Unsigned,
    };
    let report =
        adlc_evidence::check_chain_with_express(top, id, &verification, policy.allow_express)?;
    if report.signatures.commits.iter().any(|entry| {
        matches!(&entry.outcome, adlc_evidence::Outcome::EvidenceOnly { reason } if reason == "approval-by-express")
    }) {
        findings.push("Plan approval by the express lane is not accepted here (gate.allowExpress); a person must approve the plan in a new run.".into());
    }
    let express_signed = if policy.allow_express
        && let Some((statement, entry)) = statements
            .iter()
            .zip(&report.signatures.commits)
            .rfind(|(s, _)| s.predicate.step == "plan-approval")
        && statement.predicate.result == StepResult::Pass
        && entry.outcome == adlc_evidence::Outcome::Certified
    {
        adlc_evidence::actor(top, &entry.sha)? == "express"
    } else {
        false
    };
    if report.signatures.summary != "certified" && !report.eval {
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
    if existing && let Some(work) = ticket.get("existingWork") {
        let expected = adlc_evidence::existing_work_digest(work)
            .map_err(|_| error("Cannot encode existingWork; restore the approved ticket.", "Restore the approved ticket on the pull request branch, commit it, then retry verify."))?;
        for step in ["base-proof", "certificate"] {
            if let Some(statement) = latest.get(step) {
                let evidence: Vec<_> = statement
                    .predicate
                    .evidence
                    .iter()
                    .filter(|e| e.name == "existing-work")
                    .collect();
                if evidence.len() != 1 || evidence[0].digest != expected {
                    findings.push(format!("The existingWork field differs from the {step} existing-work evidence digest; restore the approved ticket and restart the run."));
                }
            }
        }
    }
    if existing
        && !latest.get("review").is_some_and(|statement| {
            statement
                .predicate
                .reviewers
                .iter()
                .any(|reviewer| reviewer.id == "spec-diff")
        })
    {
        findings.push(
            "Missing spec-diff review for existing work; run review and publish its certificate."
                .into(),
        );
    }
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
    let mut express_approved = false;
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
            "base-proof"
                | "build"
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
            (statement.predicate.step == "base-proof")
                .then(|| format!(".adlc/changes/{id}/ticket.json"))
                .as_deref(),
        )?
        else {
            findings.push(format!(
                "Wrong subject for {}; certify a commit in this pull request's history.",
                report_name(&statement.predicate.step)
            ));
            continue;
        };
        if matches!(
            statement.predicate.step.as_str(),
            "test-first" | "base-proof"
        ) && statement.predicate.result == StepResult::Pass
        {
            frozen(
                top,
                change_context,
                &subject,
                head,
                &statement.predicate.step,
                signals.contains(SignalId::BehaviorChange),
                &mut findings,
                secret,
            )?;
        }
        if statement.predicate.step == "plan-approval"
            && statement.predicate.result == StepResult::Pass
        {
            let path = format!(".adlc/changes/{id}/spec.md");
            let bytes = git::file(top, head, &path)?.ok_or_else(|| {
                error(
                    "Restore spec.md before checking plan approval.",
                    "Restore spec.md on the pull request branch, commit it, then retry verify.",
                )
            })?;
            let text =
                std::str::from_utf8(&bytes).map_err(|_| error("Fix spec.md: it must be UTF-8.", "Save spec.md as UTF-8 on the pull request branch, commit it, then retry verify."))?;
            let spec = adlc_ticket::spec::parse(text).map_err(|_| {
                error(
                    "Fix the required headings in spec.md before checking plan approval.",
                    "Fix spec.md on the pull request branch, commit it, then retry verify.",
                )
            })?;
            // Old existing-work chains did not require this section. Request
            // intent was introduced with it, so those chains must include it.
            if !signals.contains(SignalId::ExistingWork)
                || ticket["existingWork"]["intent"]["source"] == "request"
            {
                findings.extend(
                    spec.check_existing_work(signals.contains(SignalId::ExistingWork))
                        .into_iter()
                        .map(|problem| problem.message),
                );
            }
            let covered = adlc_ticket::approval::covered_ticket(&spec, ticket);
            if statement.predicate.evidence
                != [adlc_evidence::EvidenceRef {
                    name: "approved-plan".into(),
                    digest: covered.hash(),
                }]
            {
                findings.push(
                    "Plan approval does not cover the current spec and decisions; ask the owner to approve the updated plan.".into(),
                );
            } else {
                express_approved = express_signed;
            }
        }
    }
    let summary = if existing {
        crate::existing_work::check(view, id, ticket, &mut findings, secret)?
    } else {
        None
    };
    Ok(Checked {
        findings,
        existing_work: summary,
        express_approved,
    })
}

pub(crate) fn matching_subject(
    top: &Path,
    change: adlc_evidence::Change<'_>,
    head: &str,
    digest: &adlc_evidence::Digest,
    allow_base: bool,
    frozen_ticket: Option<&str>,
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
            // Run files do not affect patch ids. A rebased proof must still
            // start after its sealed ticket exists, not at an earlier code-only
            // commit with the same patch id.
            if let Some(path) = frozen_ticket {
                let boundary = recorded.as_deref().unwrap_or(head);
                let ticket = git::file(top, boundary, path)?;
                if ticket.is_none() || git::file(top, candidate, path)? != ticket {
                    continue;
                }
            }
            return Ok(Some(candidate.into()));
        }
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn frozen(
    top: &Path,
    change: adlc_evidence::Change<'_>,
    first: &str,
    head: &str,
    step: &str,
    tests_required: bool,
    findings: &mut Vec<String>,
    secret: &Secret,
) -> Result<(), Error> {
    let merge = git::text(top, &["merge-base", change.base, first])?;
    let diff = adlc_signals::diff_between(top, &merge, first).map_err(|_| {
        error(
            format!("Cannot read frozen test objects; fetch the {step} commit."),
            git::HISTORY_NEXT,
        )
    })?;
    let globs = adlc_packs::steps::may_write_test_first();
    let mut paths: Vec<_> = diff
        .files
        .iter()
        .filter(|f| step == "base-proof" || f.status != Status::Deleted)
        .filter(|f| globs.iter().any(|g| adlc_paths::glob::matches(g, &f.path)))
        .map(|f| f.path.clone())
        .collect();
    if (step == "test-first" || tests_required)
        && !diff
            .files
            .iter()
            .any(|f| f.status != Status::Deleted && paths.contains(&f.path))
    {
        findings.push(format!(
            "No changed frozen test at {step}; write the failing test and restart the run."
        ));
    }
    paths.push(".adlc/config.json".into());
    if step == "base-proof" {
        paths.push(format!(".adlc/changes/{}/ticket.json", change.run));
    }
    for path in git::changed_frozen_paths(top, first, head, &paths)? {
        findings.push(format!(
            "Changed frozen file {}; restart the run with the updated failing tests.",
            crate::report::name(&secret.scrub(&path))
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_repo as repo;

    struct Host;
    impl HostVerifier for Host {
        fn verify(&self, _: &str) -> Result<adlc_evidence::HostVerification, Error> {
            unreachable!("invalid statements fail before host verification")
        }
    }

    #[test]
    fn next_action_invalid_statement_blob() {
        let repo = repo::Repo::new();
        let blob = String::from_utf8(
            repo::output(&repo.0, &["hash-object", "-w", "--stdin"], b"not JSON\n").stdout,
        )
        .unwrap();
        let tree = String::from_utf8(
            repo::output(
                &repo.0,
                &["mktree"],
                format!("100644 blob {}\tstatement.json\n", blob.trim()).as_bytes(),
            )
            .stdout,
        )
        .unwrap();
        let commit = repo::git(
            &repo.0,
            &[
                "commit-tree",
                tree.trim(),
                "-m",
                "Synthetic invalid statement",
            ],
        );
        repo::git(
            &repo.0,
            &["update-ref", "refs/adlc/cert/synthetic", &commit],
        );
        let view = git::View::new(&repo.0, "HEAD", "HEAD").unwrap();
        git::GitRead::certificate(&git::SafeGit(repo.0.clone()), &view.path, "synthetic").unwrap();
        let policy = BasePolicy::read(&view.path, &view.base, None).unwrap();
        let error = match check(
            &view,
            "synthetic",
            &serde_json::json!({}),
            &policy,
            &Host,
            &adlc_signals::Diff::default(),
            &Secret::new(String::new()),
        ) {
            Err(error) => error,
            Ok(_) => panic!("invalid statement was accepted"),
        };
        assert_eq!(
            error.message,
            "Invalid statement; restore the certificate ref."
        );
        assert_eq!(
            error.next,
            "Restore the certificate ref with valid statements, then retry verify."
        );
    }
}
