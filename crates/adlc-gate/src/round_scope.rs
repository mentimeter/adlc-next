//! A feedback round at the gate (contract §10, "Feedback round scope at the gate" and "Plan
//! revisions in feedback rounds").
//!
//! The gate re-derives each feedback round's scope from the round record and the statement
//! chain, names it in the comment, and refuses a `round-scoped` second opinion when the round
//! needed a real one. It also requires a signed plan approval after a plan or Appendix change
//! inside a round, before that round's build.

use crate::{checks, git, policy::BasePolicy, report};
use adlc_evidence::{Secret, Statement, StepResult};
use adlc_signals::{SignalId, SignalSet};
use serde_json::Value;
use std::path::Path;

fn manifest_or_config(path: &str) -> bool {
    path == ".adlc/config.json"
        || path.ends_with("/.adlc/config.json")
        || matches!(
            path.rsplit('/').next().unwrap_or(path),
            "Cargo.toml"
                | "Cargo.lock"
                | "package.json"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "go.mod"
                | "go.sum"
                | "Gemfile.lock"
                | "poetry.lock"
                | "requirements.txt"
        )
}

fn changed_paths(diff: &adlc_signals::Diff) -> Vec<String> {
    diff.files
        .iter()
        .flat_map(|file| {
            std::iter::once(file.path.clone()).chain(file.status.renamed_from().map(str::to_owned))
        })
        .collect()
}

/// The `change` commit of a statement, when it has one.
fn change_commit(statement: &Statement) -> Option<&str> {
    statement
        .subject
        .iter()
        .find(|subject| subject.name == "change")
        .map(|subject| subject.digest.git_commit.as_str())
}

/// The covered plan and checks hash at `commit`, or `None` when a plan file is missing or
/// unreadable there.
fn plan_at(top: &Path, commit: &str, folder: &str) -> Option<(String, String)> {
    let spec_bytes = git::file(top, commit, &format!(".adlc/changes/{folder}/spec.md"))
        .ok()
        .flatten()?;
    let spec_text = String::from_utf8(spec_bytes).ok()?;
    let spec = adlc_ticket::spec::parse(&spec_text).ok()?;
    let ticket_bytes = git::file(top, commit, &format!(".adlc/changes/{folder}/ticket.json"))
        .ok()
        .flatten()?;
    let ticket: Value = serde_json::from_slice(&ticket_bytes).ok()?;
    let covered = adlc_ticket::approval::covered_ticket(&spec, &ticket);
    Some((covered.hash(), adlc_ticket::approval::checks_hash(&spec)))
}

/// Check the feedback rounds of the chain. Returns the comment lines and adds findings.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check(
    reader: &dyn git::GitRead,
    top: &Path,
    run: &str,
    folder: &str,
    statements: &[Statement],
    entries: &[(String, Vec<u8>)],
    report: &adlc_evidence::SignatureReport,
    policy: &BasePolicy,
    is_test: &dyn Fn(&str) -> bool,
    redactor: &Secret,
    findings: &mut Vec<String>,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rounds = 0u64;
    let mut first_certificate: Option<String> = None;
    for (index, statement) in statements.iter().enumerate() {
        if statement.predicate.step == "certificate"
            && first_certificate.is_none()
            && let Some(commit) = change_commit(statement)
        {
            first_certificate = Some(commit.to_owned());
        }
        if statement.predicate.step != adlc_evidence::FEEDBACK_ROUND_STEP {
            continue;
        }
        let at = index + 1;
        let mut certificate_found = None;
        for (j, st) in statements.iter().enumerate().skip(at) {
            if st.predicate.step == adlc_evidence::FEEDBACK_ROUND_STEP {
                break;
            }
            if st.predicate.step == "certificate" {
                certificate_found = Some((j, st));
                break;
            }
        }
        let Some((certificate, certificate_statement)) = certificate_found else {
            continue;
        };
        let Some(record) = checks::evidence_blob(
            reader,
            top,
            run,
            statement,
            adlc_evidence::FEEDBACK_ROUND_EVIDENCE,
        )
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) else {
            continue;
        };
        let number = record["round"].as_u64().unwrap_or(rounds + 1);
        rounds = number;
        let Some(base_commit) = record["base"].as_str() else {
            continue;
        };
        let Some(head) = change_commit(certificate_statement) else {
            continue;
        };
        let (baseline, replay) = match record["replay"].as_str() {
            Some(tree) => (tree.to_owned(), true),
            None => (base_commit.to_owned(), false),
        };
        let round_scoped = statements[index + 1..certificate].iter().any(|st| {
            st.predicate.step == "second-opinion"
                && st
                    .predicate
                    .missing_capabilities
                    .iter()
                    .any(|v| v == "round-scoped")
        });
        let second_ran = statements[index + 1..certificate].iter().any(|st| {
            st.predicate.step == "second-opinion"
                && !st
                    .predicate
                    .missing_capabilities
                    .iter()
                    .any(|v| v == "round-scoped")
        });
        let mut full: Option<&'static str> = None;
        if !git::is_ancestor(top, base_commit, head).unwrap_or(false) {
            full = Some("baseline-not-ancestor");
        }
        if full.is_none()
            && replay
            && adlc_signals::diff_between_renames(top, &baseline, head).is_err()
        {
            full = Some("baseline-missing");
        }
        if full.is_none() {
            let previous_build = statements[..index]
                .iter()
                .rev()
                .find(|st| st.predicate.step == "build");
            if previous_build.is_some_and(|st| {
                st.predicate
                    .evidence
                    .iter()
                    .any(|entry| entry.name == adlc_evidence::FLAKY_EVIDENCE)
            }) {
                full = Some("flaky-baseline");
            }
        }
        let mut signals = SignalSet::default();
        let mut carried: Vec<String> = Vec::new();
        let mut round_paths: Vec<String> = Vec::new();
        if full.is_none() {
            match adlc_signals::diff_between_renames(top, &baseline, head) {
                Ok(mut diff) => {
                    adlc_signals::mark_generated(top, base_commit, &mut diff);
                    let paths = changed_paths(&diff);
                    round_paths = paths.clone();
                    if paths.iter().any(|path| manifest_or_config(path)) {
                        full = Some("unbounded");
                    } else if paths.iter().any(|path| is_test(path)) {
                        carried.push("tests".into());
                    }
                    let fixed = checks::fixed_paths(reader, top, run, &statements[..index]);
                    if paths.iter().any(|path| fixed.contains(path)) {
                        carried.push("review-fix".into());
                    }
                    // The confirmed findings of a review or second opinion in an earlier round
                    // carry their reviewers when the round touches one of their paths.
                    let mut confirmed_paths = Vec::new();
                    for st in statements.iter().take(index) {
                        if !matches!(st.predicate.step.as_str(), "review" | "second-opinion")
                            || st.predicate.result != StepResult::Pass
                        {
                            continue;
                        }
                        if !st
                            .predicate
                            .evidence
                            .iter()
                            .any(|entry| entry.name == adlc_evidence::CONFIRMED_FINDINGS_EVIDENCE)
                        {
                            continue;
                        }
                        match checks::evidence_blob_up_to(
                            reader,
                            top,
                            run,
                            st,
                            adlc_evidence::CONFIRMED_FINDINGS_EVIDENCE,
                            64 * 1024,
                        ) {
                            Ok(bytes) => {
                                let record: Value =
                                    serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                                if record["schema"] == adlc_evidence::CONFIRMED_FINDINGS_SCHEMA {
                                    confirmed_paths.extend(
                                        record["paths"]
                                            .as_array()
                                            .into_iter()
                                            .flatten()
                                            .filter_map(|path| path.as_str().map(str::to_owned)),
                                    );
                                }
                            }
                            Err(checks::BlobProblem::Mismatch) => findings.push(format!(
                                "The confirmed-findings evidence of the {} statement before feedback round {number} does not match its digest; publish the run's original evidence ref or restore the statement.",
                                st.predicate.step
                            )),
                            Err(checks::BlobProblem::Unreadable) => {}
                        }
                    }
                    if paths.iter().any(|path| confirmed_paths.contains(path)) {
                        carried.push("confirmed-finding".into());
                    }
                    if full.is_none() {
                        let outcome = adlc_signals::diff_rules(&diff, &policy.rules);
                        if !outcome.undecided.is_empty() {
                            full = Some("unbounded");
                        } else {
                            signals.merge(outcome.raised);
                        }
                    }
                    if full.is_none() {
                        let counted = adlc_packs::test_data::counted_diff(&diff, &policy.test_data);
                        let manifests = adlc_signals::manifests(top, base_commit, &counted);
                        let wide = adlc_signals::wide_signals(
                            &counted,
                            &policy.rules,
                            is_test,
                            manifests.as_ref(),
                        );
                        signals.merge(wide);
                        if let Some(first) = first_certificate.as_deref()
                            && let Ok(mut cumulative) =
                                adlc_signals::diff_between_renames(top, first, head)
                        {
                            adlc_signals::mark_generated(top, base_commit, &mut cumulative);
                            let counted =
                                adlc_packs::test_data::counted_diff(&cumulative, &policy.test_data);
                            let manifests = adlc_signals::manifests(top, first, &counted);
                            let wide = adlc_signals::wide_signals(
                                &counted,
                                &policy.rules,
                                is_test,
                                manifests.as_ref(),
                            );
                            signals.merge(
                                wide.into_iter()
                                    .filter(|signal| signal.id == SignalId::WideChange),
                            );
                        }
                    }
                }
                Err(_) => full = Some("scope-unreadable"),
            }
        }
        let mut size = if full.is_some() {
            "pull-request".to_owned()
        } else {
            adlc_signals::steps::derive(&signals, adlc_signals::steps::ORDER).size
        };
        if full.is_none()
            && let Some(rule) = policy
                .rules
                .level_floor(round_paths.iter().map(String::as_str))
            && adlc_signals::steps::size_rank(&rule.level) > adlc_signals::steps::size_rank(&size)
        {
            size = rule.level;
        }
        let carried_any = !carried.is_empty();
        if round_scoped && (full.is_some() || carried_any || size == "deep") {
            findings.push(format!(
                "Feedback round {number} recorded the second opinion as round-scoped, but the gate derives {} for its change from `{}` to `{}`; reopen the run so that the second opinion runs.",
                full.map_or_else(|| size.clone(), |reason| format!("pull-request scope ({reason})")),
                report::quoted(&redactor.scrub(&baseline), 12),
                report::quoted(&redactor.scrub(head), 12),
            ));
        }
        let ids: Vec<String> = signals
            .iter()
            .map(|signal| report::name(&redactor.scrub(signal.id.as_str())))
            .collect();
        let carried_text = if carried.is_empty() {
            "none".to_owned()
        } else {
            carried.join(", ")
        };
        let line = if let Some(reason) = full {
            format!("Feedback round {number} ran at pull-request scope: {reason}.")
        } else {
            format!(
                "Feedback round {number}: scope `{size}` from `{}` to `{}`; signals: {}; carried: {carried_text}; second opinion: {}.",
                report::quoted(&redactor.scrub(&baseline), 12),
                report::quoted(&redactor.scrub(head), 12),
                if ids.is_empty() {
                    "none".to_owned()
                } else {
                    ids.join(", ")
                },
                if round_scoped {
                    "round-scoped"
                } else if second_ran {
                    "run"
                } else {
                    "none"
                },
            )
        };
        lines.push(line);
        // Each build in a round must run on a plan that the owner approved. A plan other
        // than the round baseline needs an earlier person-signed approval in the round; the
        // baseline plan keeps its approval earlier in the chain. A plan that is missing or
        // unreadable after a readable baseline fails the round, as does a head plan whose
        // approval is missing.
        let baseline = plan_at(top, base_commit, folder);
        let head_plan = plan_at(top, head, folder);
        let approved = |plan: &(String, String), from: usize, to: usize| {
            (from..to).any(|k| {
                let st = &statements[k];
                st.predicate.step == "plan-approval"
                    && st.predicate.result == StepResult::Pass
                    && report
                        .commits
                        .get(k)
                        .is_some_and(|entry| entry.outcome == adlc_evidence::Outcome::Certified)
                    && adlc_evidence::actor(top, &entries[k].0).is_ok_and(|actor| actor == "person")
                    && adlc_evidence::approval_evidence(&st.predicate.evidence).is_some_and(
                        |approval| {
                            approval.plan == plan.0 && approval.checks == Some(plan.1.as_str())
                        },
                    )
            })
        };
        let mut plans_ok = true;
        let mut head_checked = false;
        if baseline.is_some() {
            for (k, statement) in statements
                .iter()
                .enumerate()
                .take(certificate)
                .skip(index + 1)
            {
                if statement.predicate.step != "build" {
                    continue;
                }
                let commit = change_commit(statement).unwrap_or(head);
                let Some(plan) = plan_at(top, commit, folder) else {
                    plans_ok = false;
                    continue;
                };
                if head_plan.as_ref() == Some(&plan) {
                    head_checked = true;
                }
                if baseline.as_ref() != Some(&plan) && !approved(&plan, index + 1, k) {
                    plans_ok = false;
                }
            }
            match &head_plan {
                None => plans_ok = false,
                Some(plan) if !head_checked && baseline.as_ref() != Some(plan) => {
                    let deadline = ((index + 1)..certificate)
                        .find(|&k| {
                            statements[k].predicate.step == "build"
                                && change_commit(&statements[k])
                                    .and_then(|commit| plan_at(top, commit, folder))
                                    .as_ref()
                                    == Some(plan)
                        })
                        .unwrap_or(certificate);
                    if !approved(plan, index + 1, deadline) {
                        plans_ok = false;
                    }
                }
                Some(_) => {}
            }
        }
        if !plans_ok {
            findings.push(format!(
                "Feedback round {number} changed the covered plan without a signed plan revision before its build; ask the owner to approve the revised plan, or restore the plan files."
            ));
        }
    }
    // A `round-scoped` mark outside a feedback round is not a capability ADLC may claim.
    let has_round = statements
        .iter()
        .any(|statement| statement.predicate.step == adlc_evidence::FEEDBACK_ROUND_STEP);
    let in_round = |index: usize| {
        let mut inside = false;
        for statement in statements.iter().take(index) {
            if statement.predicate.step == adlc_evidence::FEEDBACK_ROUND_STEP {
                inside = true;
            } else if statement.predicate.step == "certificate" && inside {
                inside = false;
            }
        }
        inside
    };
    for (index, statement) in statements.iter().enumerate() {
        if statement
            .predicate
            .missing_capabilities
            .iter()
            .any(|value| value == "round-scoped")
            && has_round
            && (statement.predicate.step != "second-opinion"
                || statement.predicate.result != StepResult::Pass
                || !in_round(index))
        {
            findings.push(
                "A statement other than a passing second opinion in a feedback round records the missing capability `round-scoped`; remove it and publish a new certificate.".into(),
            );
        }
    }
    lines
}
