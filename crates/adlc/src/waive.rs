//! A person's waiver of a `not-run` step, and the eval policy's waiver
//! (contract 7.1 and 9.3).
use crate::{
    git::Repo,
    refusal::Refusal,
    signing,
    state::{self, RunStatus},
};
use adlc_evidence::{
    EvidenceRef, PREDICATE_TYPE, STATEMENT_TYPE, Statement, StepResult, Subject, Tool, WAIVER_STEP,
};
use serde_json::json;

/// The terminal word that signs a waiver.
pub const CONFIRM_WORD: &str = "waive";

fn statement(repo: &Repo, run: &str, evidence: EvidenceRef) -> Result<Statement, Refusal> {
    Ok(Statement {
        _type: STATEMENT_TYPE.into(),
        predicate_type: PREDICATE_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: adlc_evidence::subject(&repo.top, "HEAD", None)
                .map_err(signing::evidence_error)?,
        }],
        predicate: adlc_evidence::Predicate {
            eval: false,
            ticket: run.into(),
            step: WAIVER_STEP.into(),
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![evidence],
            tool: Tool {
                version: crate::version().into(),
                policy: None,
                build: None,
            },
            previous: None,
            time: adlc_evidence::timestamp(),
        },
    })
}

fn nothing_to_waive(step: &str) -> Refusal {
    Refusal::new(
        "nothing-to-waive",
        format!("Step {step} has no not-run statement to waive in this run."),
        "Run adlc-next status to see which steps did not run, then waive one of them.",
    )
    .for_owner()
}

fn target(repo: &Repo, run: &str, step: &str) -> Result<adlc_evidence::WaiverTarget, Refusal> {
    adlc_evidence::waiver_target(&repo.top, run, step)
        .map_err(|e| Refusal::new("evidence", e.message, e.next))?
        .ok_or_else(|| nothing_to_waive(step))
}

/// The text the owner reads before they sign a waiver. The reason comes from the agent,
/// so its hidden characters show as escapes.
pub fn prompt(step: &str, reason: &str) -> String {
    let reason = crate::remote_decision::escaped(reason);
    format!(
        "Step {step} did not run: {reason}\n\nA waiver lets the pull request gate accept this change without {step}. It is signed in your name."
    )
}

/// Signs a person's waiver of the `not-run` statement of `step` in `run`.
/// `confirm` shows the prompt and returns true only when the owner confirms.
/// A second waiver of the same statement returns the first one.
pub fn waive(
    repo: &Repo,
    run: &str,
    step: &str,
    confirm: &mut dyn FnMut(&str) -> bool,
) -> Result<String, Refusal> {
    if !crate::ids::is_ticket_id(run) {
        return Err(Refusal::new(
            "bad-request",
            "The run id is not a ticket id.",
            "Use the run id returned by start, then run adlc-next approve --waive again.",
        ));
    }
    if !adlc_evidence::WAIVABLE_STEPS.contains(&step) {
        return Err(Refusal::new(
            "bad-request",
            format!("Step {step} cannot be waived."),
            format!(
                "Name one of these steps: {}.",
                adlc_evidence::WAIVABLE_STEPS.join(", ")
            ),
        )
        .for_owner());
    }
    let st = state::load(&repo.common_dir, run)?;
    if st.eval {
        return Err(crate::approve::eval_refusal());
    }
    if st.status != RunStatus::Open {
        return Err(Refusal::new(
            "run-not-open",
            "The run is not open, so it cannot record a waiver.",
            "Start a new run for this change. Waive a step while its run is open.",
        )
        .for_owner());
    }
    let shown = target(repo, run, step)?;
    if let Some(existing) = shown.existing {
        return Ok(existing);
    }
    if !confirm(&prompt(step, &shown.reason)) {
        return Err(Refusal::new(
            "waiver-cancelled",
            format!("Step {step} was not waived."),
            format!("Run adlc-next approve --waive {step} when you decide to waive it."),
        )
        .for_owner());
    }
    let dir = state::run_dir(&repo.common_dir, run);
    let _lock = crate::approve::lock_for_approval(&dir)?;
    let st = state::load(&repo.common_dir, run)?;
    if st.status != RunStatus::Open {
        return Err(Refusal::new(
            "run-not-open",
            "The run closed while you read the waiver, so nothing was signed.",
            "Start a new run for this change. Waive a step while its run is open.",
        )
        .for_owner());
    }
    // Sign only the statement the owner read.
    let current = target(repo, run, step)?;
    if current.evidence != shown.evidence {
        return Err(Refusal::new(
            "waiver-changed",
            format!(
                "The not-run statement of {step} changed while you read it, so nothing was signed."
            ),
            format!("Run adlc-next approve --waive {step} again to read the current one."),
        )
        .for_owner());
    }
    if let Some(existing) = current.existing {
        return Ok(existing);
    }
    let signer = signing::load_for_approval(&repo.top)?.signer;
    let digest = current.evidence.digest.clone();
    let commit = adlc_evidence::append_waiver(
        &repo.top,
        run,
        statement(repo, run, current.evidence)?,
        &signer,
    )
    .map_err(signing::evidence_error)?;
    state::append_log(
        &dir,
        &json!({"ts":crate::engine::now_millis(),"event":"not-run-waived","by":"person","source":"terminal","step":step,"waived":digest,"commit":commit}),
    )
    .map_err(|_| {
        Refusal::new(
            "state-io",
            "The waiver was written but the run log could not be saved.",
            "Make the run folder writable, then call next.",
        )
    })?;
    Ok(commit)
}

/// The human gate policy's waiver after it answered `continue` to `not-run-<step>`, once
/// a person's grant opened the step's waiver gate and the model approver approved it
/// (contract §7.2, "Policy answers"). It carries `Adlc-Actor: policy` and
/// `Adlc-Approver: model`, never `person`. Returns the waiver commit, or the existing
/// waiver of the same statement. `signed` turns true once a waiver of the statement is
/// in the chain, so the caller keeps the policy answer when a later write fails.
pub(crate) fn waive_policy(
    repo: &Repo,
    st: &state::RunState,
    step: &str,
    grant: Option<&str>,
    signed: &mut bool,
) -> Result<String, Refusal> {
    if st.eval || !adlc_evidence::WAIVABLE_STEPS.contains(&step) {
        return Err(Refusal::new(
            "policy-approval",
            format!("The human gate policy cannot waive {step}."),
            "Ask the owner to decide.",
        ));
    }
    let current = target(repo, &st.run, step)?;
    if let Some(existing) = current.existing {
        *signed = true;
        return Ok(existing);
    }
    let signer = signing::for_run(repo, st, None)?.signer;
    let digest = current.evidence.digest.clone();
    let commit = adlc_evidence::append_policy(
        &repo.top,
        &st.run,
        statement(repo, &st.run, current.evidence)?,
        &signer,
        adlc_evidence::Approver::Model,
    )
    .map_err(signing::evidence_error)?;
    *signed = true;
    let mut event = json!({"ts":crate::engine::now_millis(),"event":"not-run-waived","by":"policy","approver":adlc_evidence::Approver::Model.as_str(),"step":step,"waived":digest,"commit":commit});
    if let Some(grant) = grant {
        event["grant"] = json!(grant);
    }
    state::append_log(&state::run_dir(&repo.common_dir, &st.run), &event).map_err(|_| {
        Refusal::new(
            "state-io",
            "The waiver was written but the run log could not be saved.",
            "Make the run folder writable, then call next.",
        )
    })?;
    Ok(commit)
}

/// The eval policy's waiver after it answered `continue` to `not-run-<step>`.
/// It is eval-marked and never a person's. Returns the waiver commit, or none
/// when the step has no not-run statement or already has a waiver.
pub(crate) fn waive_eval(
    repo: &Repo,
    st: &state::RunState,
    mode: &crate::eval::EvalMode,
    question: &str,
) -> Result<Option<String>, Refusal> {
    let Some(step) = question.strip_prefix("not-run-") else {
        return Ok(None);
    };
    if !st.eval || !adlc_evidence::WAIVABLE_STEPS.contains(&step) {
        return Ok(None);
    }
    let Some(target) = adlc_evidence::waiver_target(&repo.top, &st.run, step)
        .map_err(|e| Refusal::new("evidence", e.message, e.next))?
    else {
        return Ok(None);
    };
    if target.existing.is_some() {
        return Ok(None);
    }
    let signer = signing::for_run(repo, st, Some(mode))?.signer;
    if !matches!(signer, adlc_evidence::Signer::Eval { .. }) {
        return Err(crate::approve::eval_refusal());
    }
    adlc_evidence::append_local(
        &repo.top,
        &st.run,
        statement(repo, &st.run, target.evidence)?,
        &signer,
    )
    .map(Some)
    .map_err(signing::evidence_error)
}
