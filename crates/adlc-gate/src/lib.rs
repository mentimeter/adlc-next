//! Pull request verification using only trusted-base policy and git objects.
use adlc_evidence::{HostVerifier, Secret};
pub mod base_move;
pub mod bots;
mod broad_tests;
mod capabilities;
mod checks;
pub mod cli;
pub mod comment;
mod deferred;
mod exempt;
mod flaky;
pub mod git;
pub mod github_approval;
mod known_base;
mod matrix;
mod mode;
pub mod policy;
pub mod practices;
#[cfg(test)]
mod preserved_behaviour_tests;
mod producer;
mod report;
mod retroactive;
mod review_eval;
mod round_scope;
pub mod stack;
pub mod test_first_off;
mod ticket;
mod times;
mod unproven;
pub use broad_tests::{CiCheck, CiState};
pub use comment::{Comment, Comments, GitHubComments};
pub use git::{GitRead, SafeGit};
pub use mode::Mode;
pub use report::{ExistingCommit, Report, Retroactive, Verdict};
pub struct Input<'a> {
    pub base: &'a str,
    pub head: &'a str,
    pub pr: u64,
    pub mode: Option<Mode>,
    pub redactor: &'a Secret,
}
pub fn verify(
    input: Input<'_>,
    git: &dyn GitRead,
    host: &dyn HostVerifier,
    comments: &dyn Comments,
) -> Report {
    verify_with_eval(input, git, host, comments, false)
}

/// Harness opt-in also requires permission from the trusted base.
pub fn verify_with_eval(
    input: Input<'_>,
    git: &dyn GitRead,
    host: &dyn HostVerifier,
    comments: &dyn Comments,
    allow_eval: bool,
) -> Report {
    verify_at(
        input,
        git,
        host,
        comments,
        allow_eval,
        &adlc_evidence::timestamp(),
    )
}

/// Like [`verify_with_eval`], with the gate's clock at `now`, a UTC time
/// `YYYY-MM-DDTHH:MM:SSZ`. The gate holds statement times against this clock
/// (contract §10, "Statement times").
pub fn verify_at(
    input: Input<'_>,
    git: &dyn GitRead,
    host: &dyn HostVerifier,
    comments: &dyn Comments,
    allow_eval: bool,
    now: &str,
) -> Report {
    adlc_evidence::reuse_object_reads(|| verify_scoped(input, git, host, comments, allow_eval, now))
}

fn verify_scoped(
    input: Input<'_>,
    git: &dyn GitRead,
    host: &dyn HostVerifier,
    comments: &dyn Comments,
    allow_eval: bool,
    now: &str,
) -> Report {
    let refusal = |e: adlc_evidence::Error| Report {
        verdict: Verdict::Refused,
        text: input.redactor.scrub(&e.to_string()),
        retroactive: None,
    };
    let view = match git::View::new(git.repo(), input.base, input.head) {
        Ok(v) => v,
        Err(e) => return refusal(e),
    };
    let policy = match policy::BasePolicy::read(&view.path, &view.base, input.mode) {
        Ok(p) => p,
        Err(e) => return refusal(e),
    };
    if policy.mode == Mode::Off {
        return Report {
            verdict: Verdict::Off,
            text: "adlc-next verify: off".into(),
            retroactive: None,
        };
    }
    if allow_eval && !policy.allow_eval {
        return refusal(adlc_evidence::Error { message:"The trusted base refuses --allow-eval.".into(), next:"Run without the flag for production verification. Only an eval harness base may set gate.allowEval to true.".into() });
    }
    let mut eval_report = None;
    let mut eval_seen = false;
    let mut stacked = None;
    let mut bot = None;
    let mut bot_note = None;
    let mut exempted = false;
    let mut exempt_note = None;
    let mut broad_tests = None;
    let mut comment_producer_warnings: Vec<String> = Vec::new();
    let mut comment_producer_violations: Vec<String> = Vec::new();
    let mut producer_violation_count = 0usize;
    let mut comment_broad_findings: Vec<String> = Vec::new();
    let mut broad_finding_count = 0usize;
    let checked = (|| {
        let merge = git::merge_base(&view.path, &view.base, &view.head)?;
        let mut diff =
            adlc_signals::diff_between_renames(&view.path, &merge, &view.head).map_err(|_| {
                git::error(
                    "Cannot read the committed diff; fetch base and head objects.",
                    git::HISTORY_NEXT,
                )
            })?;
        adlc_signals::mark_generated(&view.path, &merge, &mut diff);
        // A listed bot account's dependency-only pull request needs no run (contract §10).
        match bots::check(&view, &diff, &policy, comments, input.pr) {
            bots::Outcome::Passed(login) => {
                bot = Some(login);
                return Ok(checks::Checked::default());
            }
            bots::Outcome::NotApplied(reason) => bot_note = Some(reason),
            bots::Outcome::Skipped => {}
        }
        // A pull request that changes only exempt paths needs no run (contract §10).
        match exempt::check(&view, &diff, &policy) {
            exempt::Outcome::Passed => {
                exempted = true;
                return Ok(checks::Checked::default());
            }
            exempt::Outcome::NotApplied(reason) => exempt_note = Some(reason),
            exempt::Outcome::Skipped => {}
        }
        let ticket::Found {
            id,
            folder,
            ticket,
            stacked: selected,
        } = ticket::find(&view.path, &view.base, &view.head, &diff)?;
        stacked = selected;
        git.certificate(&view.path, &id)?;
        let entries = adlc_evidence::read_chain(&view.path, &id)?;
        eval_seen = entries.iter().any(|(_, bytes)| {
            serde_json::from_slice::<serde_json::Value>(bytes)
                .is_ok_and(|v| v["predicate"]["eval"] == true)
        });
        if !allow_eval && eval_seen {
            return Err(adlc_evidence::Error {
                message: "Eval evidence is not a person's certificate.".into(),
                next:
                    "Use --allow-eval only in an eval harness; never in a repository gate workflow."
                        .into(),
            });
        }
        let chain =
            match adlc_evidence::check_chain(&view.path, &id, &adlc_evidence::Verify::Unsigned) {
                Ok(chain) => chain,
                Err(error) if error.message.starts_with("newer-writer:") => {
                    return Ok(newer_writer_checked(&entries, &policy, input.redactor));
                }
                Err(error) => return Err(error),
            };
        if chain.eval {
            eval_report = Some(chain.signatures);
        }
        let clock = times::Clock::at(now.to_string(), comments, input.pr);
        let mut checked = match checks::check(
            &view,
            &id,
            &folder,
            &ticket,
            &policy,
            host,
            &diff,
            input.redactor,
            git,
            &clock,
        ) {
            Ok(checked) => checked,
            Err(error) if error.message.starts_with("newer-writer:") => {
                return Ok(newer_writer_checked(&entries, &policy, input.redactor));
            }
            Err(error) => return Err(error),
        };
        let producer = crate::producer::check(
            &adlc_evidence::read_chain(&view.path, &id)?
                .iter()
                .filter_map(|(_, bytes)| {
                    serde_json::from_slice::<adlc_evidence::Statement>(bytes).ok()
                })
                .collect::<Vec<_>>(),
            &policy,
            comments,
            input.redactor,
        );
        producer_violation_count = producer.violations.len();
        for notice in producer.warnings {
            checked.producer_warnings.push(notice.report);
            comment_producer_warnings.push(notice.comment);
        }
        for notice in producer.violations {
            checked.violations.push(notice.report);
            comment_producer_violations.push(notice.comment);
        }
        // A run that started on a parent branch passes only after its parent merged (§10,
        // "Runs on a parent branch").
        if let Some(finding) = stack::parent_finding(&view.path, &view.base, &view.head, &ticket)? {
            checked.findings.push(finding);
        }
        // Broad tests that CI runs need their CI checks on the certified commit (contract §10).
        let before_broad = checked.findings.len();
        {
            let mut findings = crate::broad_tests::Findings {
                report: &mut checked.findings,
                comment: &mut comment_broad_findings,
            };
            broad_tests = crate::broad_tests::check(
                &view,
                &id,
                git,
                comments,
                input.redactor,
                &mut findings,
                checked.preserved_ci,
            );
        }
        broad_finding_count = checked.findings.len() - before_broad;
        Ok(checked)
    })();
    // Eval refusal fails even in warn mode.
    let refused_eval = checked
        .as_ref()
        .is_err_and(|e| e.message == "Eval evidence is not a person's certificate.");
    let checks::Checked {
        findings,
        retroactive: summary,
        express_approved,
        config_only_no_test,
        preserved_behaviour_no_test,
        preserved_ci: _,
        changed_tests,
        changed_branch_tests,
        removed_branch_tests,
        no_test_proof,
        changed_checks,
        flaky,
        unproven,
        known_base,
        reviews,
        rounds,
        practices,
        checks_not_frozen,
        waived,
        visual_not_run,
        violations,
        gate_record,
        grant,
        trust_root_opened,
        delegated,
        countersigned,
        carried,
        matrix,
        producer_warnings,
        newer_writer_warn,
    } = checked.unwrap_or_else(|e| checks::Checked {
        findings: vec![e.to_string()],
        ..checks::Checked::default()
    });
    // Never render the recorded claim as a success summary alongside findings.
    let retroactive = (findings.is_empty() && violations.is_empty() && !eval_seen)
        .then_some(summary)
        .flatten();
    let verdict = if refused_eval {
        Verdict::Refused
    } else if !violations.is_empty() {
        // A human gate policy or floor violation fails in warn and enforce (contract §10).
        Verdict::Fail
    } else if findings.is_empty() {
        if newer_writer_warn {
            Verdict::Warn
        } else if eval_seen {
            Verdict::Eval
        } else {
            Verdict::Pass
        }
    } else if policy.mode == Mode::Warn && !eval_seen {
        Verdict::Warn
    } else {
        Verdict::Fail
    };
    let mut text = format!("{}\nadlc-next verify: {:?}\n", comment::MARKER, verdict);
    if let Some(report) = &eval_report {
        text.push_str(&format!(
            "Eval evidence: {}\n",
            serde_json::to_string(report).expect("signature report")
        ));
    } else if matches!(policy.signing.signer, adlc_evidence::Signer::Unsigned) {
        text.push_str("Signing mode: unsigned (not certified).\n");
    }
    if let Some(stack) = &stacked {
        text.push_str(&format!(
            "Stacked pull request: judged run {} only. Its merged parent runs: {}.\n",
            report::name(&stack.child),
            stack
                .merged
                .iter()
                .map(|id| report::name(id))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(login) = &bot {
        text.push_str(&format!(
            "Dependency update by the bot account {} (gate.botAccounts): the diff raises only `dependency-change`, so the gate required no run.\n",
            report::name(login)
        ));
    }
    if let Some(reason) = &bot_note {
        text.push_str(&format!(
            "The bot account rule (gate.botAccounts) did not apply: {}. The normal rules apply.\n",
            // Reasons are fixed text with names already quoted by report::name.
            reason.trim_end_matches('.')
        ));
    }
    if exempted {
        text.push_str("Every changed path matches gate.exemptPaths of the trusted base, so the gate required no run. No run checked this change.\n");
    }
    if let Some(reason) = &exempt_note {
        text.push_str(&format!(
            "The exempt path rule (gate.exemptPaths) did not apply: {}. The normal rules apply.\n",
            // Reasons are fixed text with names already quoted by report::name.
            reason.trim_end_matches('.')
        ));
    }
    for finding in violations.iter().chain(&findings) {
        text.push_str(&format!("- {finding}\n"));
    }
    for warning in &producer_warnings {
        text.push_str(&format!("{warning}\n"));
    }
    if let Some(record) = &gate_record {
        text.push_str(&format!(
            "Human gates: {}.\n",
            human_gates(record, grant.as_deref(), "by the policy")
        ));
        // An older run's decision on a gate that no longer exists shows no line.
        for decision in record.decisions.iter().filter(|decision| {
            !adlc_signals::gates::OBSOLETE_GATES.contains(&decision.gate.as_str())
        }) {
            let under = decision
                .grant
                .as_deref()
                .map_or_else(String::new, |id| format!(", grant {}", report::name(id)));
            let reason = decision
                .reason
                .as_deref()
                .map_or_else(String::new, |reason| {
                    format!(
                        ". Reason: {}",
                        report::quoted(&input.redactor.scrub(reason), 200)
                    )
                });
            text.push_str(&format!(
                "Decided by the human gate policy ({}{under}): {} for {}: {}{reason}\n",
                report::name(&decision.approver),
                report::name(&decision.gate),
                report::name(&decision.question),
                report::quoted(&input.redactor.scrub(&decision.answer), 80)
            ));
        }
        if record
            .decisions
            .iter()
            .any(|decision| decision.approver == adlc_evidence::Approver::Github.as_str())
        {
            // The host names the author; the check above confirmed the run's record of it.
            let author = comments.pull_request(input.pr).map_or_else(
                |_| "The pull request author".to_string(),
                |pull| {
                    format!(
                        "The pull request author {}",
                        report::name(&input.redactor.scrub(&pull.author.login))
                    )
                },
            );
            text.push_str(&format!(
                "{author} approved the plan of this retroactive run automatically. No person approved the plan in the run.\n",
            ));
        }
    }
    if trust_root_opened {
        text.push_str("This change touches a trust root. The base's `trustRoot` human gate and the run's grant let the policy decide after the plan.\n");
    }
    for (id, count) in &delegated {
        text.push_str(&format!(
            "Signed by a delegated run signer: {count} statement{} under the owner's remote decision {}. The key proves no person.\n",
            if *count == 1 { "" } else { "s" },
            report::name(id)
        ));
    }
    if let Some((id, commit)) = &countersigned {
        text.push_str(&format!(
            "Countersigned by the owner: remote decision {} binds the closing statement {}.\n",
            report::name(id),
            report::name(commit)
        ));
    }
    if let Some((commit, how)) = &carried {
        text.push_str(&format!(
            "Certificate carried through conflict resolution at {} ({how}).\n",
            report::name(commit)
        ));
    }
    if express_approved {
        text.push_str("Plan approved by the express lane; no person approved the plan.\n");
    }
    for waiver in &waived {
        let by = match &waiver.grant {
            _ if eval_seen => "the eval policy".to_string(),
            Some(id) => format!("the human gate policy (model, grant {})", report::name(id)),
            None => "a person".to_string(),
        };
        text.push_str(&format!(
            "Step {} did not run; {by} waived it. Reason: {}\n",
            report::name(&waiver.step),
            report::quoted(&input.redactor.scrub(&waiver.reason), 200)
        ));
    }
    if let Some(reason) = &visual_not_run {
        text.push_str(&format!(
            "Step {} did not run, and no one waived it. Reason: {}\n",
            report::name("visual-check"),
            report::quoted(&input.redactor.scrub(reason), 200)
        ));
    }
    if checks_not_frozen {
        text.push_str("Plan approved before approvals recorded the Appendix checks; the gate did not compare them with the approved checks.\n");
    }
    if !changed_tests.is_empty() {
        text.push_str(&format!(
            "Tests changed after test-first: {}. Review them with the change.\n",
            changed_tests
                .iter()
                .map(|path| report::name(&input.redactor.scrub(path)))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for (path, blob, head) in &changed_branch_tests {
        text.push_str(&format!(
            "Tests changed after the recorded head: {}. Restore it from blob {} at {}.\n",
            report::name(&input.redactor.scrub(path)),
            report::name(&input.redactor.scrub(blob)),
            report::name(&input.redactor.scrub(head)),
        ));
    }
    for (path, test) in &removed_branch_tests {
        text.push_str(&format!(
            "Removed branch test {} in {} after the recorded head; recorded and confirmed by tests review.\n",
            report::name(&input.redactor.scrub(test)),
            report::name(&input.redactor.scrub(path)),
        ));
    }
    if let Some(reason) = &no_test_proof {
        text.push_str(&format!(
            "test-first passed without a failing test: {}\n",
            report::quoted(&input.redactor.scrub(reason), 200)
        ));
    }
    if changed_checks {
        text.push_str("The Appendix checks in spec.md differ from the checks the owner approved. Build ran the current checks.\n");
    }
    for line in flaky
        .iter()
        .chain(&unproven)
        .chain(&known_base)
        .chain(&reviews)
        .chain(&rounds)
        .chain(&practices)
        .chain(&broad_tests)
    {
        text.push_str(line);
        text.push('\n');
    }
    if let Some(summary) = &retroactive {
        text.push_str(&summary.text(config_only_no_test, preserved_behaviour_no_test));
    }
    text.push_str("Statement removal protection (9.5): not-checked.\n");
    text = input.redactor.scrub(&text);
    // The pull request comment is Markdown with one row for each step. The report keeps the
    // full plain text for the job log.
    let mut notes = Vec::new();
    if eval_report.is_none() && matches!(policy.signing.signer, adlc_evidence::Signer::Unsigned) {
        notes.push("**Signing:** unsigned (not certified)".to_string());
    }
    if let Some(stack) = &stacked {
        notes.push(format!(
            "**Stacked pull request:** judged run {} only; merged parent runs: {}",
            report::name(&stack.child),
            stack
                .merged
                .iter()
                .map(|id| report::name(id))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !producer_warnings.is_empty() {
        let lines = if comment_producer_warnings.len() == producer_warnings.len() {
            &comment_producer_warnings
        } else {
            &producer_warnings
        };
        for warning in lines {
            notes.push(warning.clone());
        }
    }
    if let Some(summary) = &retroactive {
        notes.push(format!(
            "**Retroactive run:** {} {} on base `{}`, up to `{}`",
            summary.commit_count,
            if summary.commit_count == 1 {
                "commit"
            } else {
                "commits"
            },
            &summary.base[..12],
            &summary.head[..12]
        ));
    }
    if trust_root_opened {
        notes.push("**Trust root:** the change touches a trust root; the base's `trustRoot` human gate and the run's grant let the policy decide after the plan".into());
    }
    for (id, count) in &delegated {
        notes.push(format!(
            "**Delegated run signer:** {count} statement{} under the owner's remote decision {}; the key proves no person",
            if *count == 1 { "" } else { "s" },
            report::name(id)
        ));
    }
    if let Some((id, commit)) = &countersigned {
        notes.push(format!(
            "**Countersigned by the owner:** remote decision {} binds the closing statement {}",
            report::name(id),
            report::name(commit)
        ));
    }
    let no_run = match (&bot, exempted) {
        (Some(login), _) => Some(format!(
            "Dependency update by the bot account {} (`gate.botAccounts`): the diff raises only `dependency-change`, so the gate required no run.",
            report::name(login)
        )),
        (None, true) => Some("Every changed path matches `gate.exemptPaths` of the trusted base, so the gate required no run.".to_string()),
        (None, false) => None,
    };
    let comment_violations: Vec<String> = if comment_producer_violations.len()
        == producer_violation_count
        && violations.len() >= producer_violation_count
    {
        let split = violations.len() - producer_violation_count;
        violations[..split]
            .iter()
            .cloned()
            .chain(comment_producer_violations.iter().cloned())
            .collect()
    } else {
        violations.clone()
    };
    let comment_findings: Vec<String> = if comment_broad_findings.len() == broad_finding_count
        && findings.len() >= broad_finding_count
    {
        let split = findings.len() - broad_finding_count;
        findings[..split]
            .iter()
            .cloned()
            .chain(comment_broad_findings.iter().cloned())
            .collect()
    } else {
        findings.clone()
    };
    let blocking: Vec<String> = comment_violations
        .into_iter()
        .chain(comment_findings)
        .collect();
    let body = input.redactor.scrub(&matrix::comment(&matrix::Parts {
        verdict: &verdict,
        blocking: &blocking,
        spec_url: matrix
            .spec
            .as_deref()
            .and_then(|path| comments.file_url(&view.head, path)),
        commit_url: comments.commit_url(&view.head),
        matrix: &matrix,
        human_gates: gate_record
            .as_ref()
            .map(|record| human_gates(record, grant.as_deref(), "by policy")),
        notes,
        no_run,
    }));
    // A refused or failed eval chain still replaces any earlier status comment.
    if verdict != Verdict::Eval
        && let Err(e) = comment::upsert(comments, input.pr, &body)
    {
        text.push_str(
            &input
                .redactor
                .scrub(&format!("Cannot update status comment: {e}")),
        );
    }
    Report {
        verdict,
        text,
        retroactive,
    }
}

/// The result of a run whose chain holds a statement from a newer adlc-next. The run checks
/// are skipped and the step of each newer statement reads "Not checked".
fn newer_writer_checked(
    entries: &[(String, Vec<u8>)],
    policy: &policy::BasePolicy,
    redactor: &Secret,
) -> checks::Checked {
    let mut steps: Vec<String> = Vec::new();
    let mut versions: Vec<String> = Vec::new();
    for (_, bytes) in entries {
        let value: serde_json::Value =
            serde_json::from_slice(bytes).unwrap_or(serde_json::Value::Null);
        let step = value["predicate"]["step"].as_str().unwrap_or("unknown");
        let version = value["predicate"]["tool"]["version"].as_str().unwrap_or("");
        let newer = adlc_evidence::newer_writer(bytes).is_some()
            || (!checks::statement_kind(step)
                && adlc_evidence::release::compare_versions(version, env!("CARGO_PKG_VERSION"))
                    == Some(std::cmp::Ordering::Greater));
        if !newer {
            continue;
        }
        let step = redactor.scrub(if step.is_empty() { "unknown" } else { step });
        if !steps.contains(&step) {
            steps.push(step);
        }
        let version = version.to_string();
        if !versions.contains(&version) {
            versions.push(version);
        }
    }
    let fail = matches!(policy.newer_writer, policy::NewerWriter::Fail);
    let writers = if versions.is_empty() {
        "an unknown version".to_string()
    } else {
        versions
            .iter()
            .map(|version| format!("adlc-next {}", report::name(&redactor.scrub(version))))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let gate = report::name(&redactor.scrub(env!("CARGO_PKG_VERSION")));
    let line = format!(
        "Newer writer: {writers} wrote statements this gate does not know; this gate is adlc-next {gate}. Update the gate pin to a release that reads the data, or publish a release that reads the data."
    );
    let mut checked = checks::Checked {
        matrix: crate::matrix::Matrix {
            rows: crate::matrix::newer_writer_rows(&steps, fail),
            level: None,
            spec: None,
        },
        ..checks::Checked::default()
    };
    if fail {
        checked.findings.push(line);
    } else {
        checked.producer_warnings.push(line);
        checked.newer_writer_warn = true;
    }
    checked
}

/// The human gate counts of a run, for the report and for the pull request comment.
fn human_gates(record: &adlc_signals::gates::Record, grant: Option<&str>, policy: &str) -> String {
    let granted = match (grant, record.counts.grant) {
        (_, 0) => String::new(),
        (Some(id), count) => format!(", {count} under grant {}", report::name(id)),
        (None, count) => format!(", {count} under a grant"),
    };
    // A proxy answer is never a person's, so the report names it apart.
    let proxy = match record.counts.proxy {
        0 => String::new(),
        count => format!(", {count} answered by a proxy, not a person"),
    };
    // A leader answer is never a person's either.
    let leader = match record.counts.leader {
        0 => String::new(),
        count => format!(", {count} answered by a leader chat, not a person"),
    };
    format!(
        "{} decided by a person, {} {policy}{granted}{proxy}{leader}",
        record.counts.person, record.counts.policy
    )
}
