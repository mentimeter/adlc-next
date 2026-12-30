//! Workflow wiring only; the review crate owns the second-opinion state machine.
use crate::{
    state::Question,
    steps::{CheckCtx, Dispatch, DispatchInput, Outcome, Step},
};
use adlc_models::Provider;
use adlc_review::step::{self, Action, Context, Kind};
use std::path::Path;

pub fn review_like(id: &str) -> bool {
    matches!(id, "review" | "second-opinion")
}

/// The run's `review.autofix` level, fixed at start. A run without a recorded level, such
/// as one started before the setting existed, uses `medium`.
pub(crate) fn run_autofix(ctx: &CheckCtx) -> adlc_review::config::Autofix {
    crate::state::load_from_dir(ctx.state_dir, ctx.run)
        .ok()
        .and_then(|st| st.review_autofix)
        .unwrap_or_default()
}
pub fn load(dir: &Path, id: &str) -> adlc_review::Result<Option<adlc_review::state::State>> {
    adlc_review::state::load_kind(dir, Kind::for_step(id))
}
pub fn terminal(dir: &Path, id: &str) -> adlc_review::Result<Option<step::Terminal>> {
    step::terminal_kind(dir, Kind::for_step(id))
}
pub fn may_write(ctx: &CheckCtx, id: &str) -> Vec<String> {
    step::may_write_kind(ctx.state_dir, ctx.folder, Kind::for_step(id)).unwrap_or_default()
}

/// The `confirm` kind through which the owner accepts or restarts a review wait.
pub const CONFIRM_KIND: &str = "review-handover";

/// The next action when an agent tries to accept or restart a review wait.
pub(crate) fn owner_only_next(step: &str) -> String {
    format!(
        "Only the owner can accept or restart {step}. Call confirm with kind `{CONFIRM_KIND}` and params `{{\"answer\":\"accept\"}}` or `{{\"answer\":\"restart\"}}`, then follow the reply's instruction to ask the owner. Otherwise relay the open question's options to the owner."
    )
}

pub(crate) fn handover_id(id: &str) -> String {
    format!("handover-{id}")
}

/// Outside `done`: the owner handover that still waits.
pub(crate) fn waiting_owner(
    ctx: &CheckCtx,
    id: &str,
) -> adlc_review::Result<Option<adlc_review::state::State>> {
    Ok(load(ctx.state_dir, id)?.filter(adlc_review::state::State::waiting_owner))
}

/// The owner question of a review-like step. Review has no rounds limit, so every
/// handover can only stop.
pub(crate) fn handover(id: &str, text: String) -> Outcome {
    let options = vec!["stop".into()];
    let accept = format!("accept this outcome, which passes {id} with a needs-attention statement");
    let text = format!(
        "{text} The owner can also {accept}, or restart {id} at round 1 on the current tree. Only the owner can choose these: they confirm the `{CONFIRM_KIND}` page."
    );
    Outcome::Ask {
        questions: vec![Question {
            id: handover_id(id),
            text,
            options,
            recommended: None,
            reason: None,
            ..Default::default()
        }],
    }
}
pub fn step() -> Step {
    Step {
        id: "second-opinion",
        instruction: "Call done for an independent whole-change second opinion. Dispatch the verifier, the fix reviewer or fresh-context fixer exactly as given. Write second-opinion-verdicts.json and each answer file without committing them; done takes them from the working tree. Commit only code or test fixes before calling done. Relay only the owner questions that done returns, without deciding them yourself. If a subagent asks for leave or says it cannot finish, do not wait in chat: call done again, and done asks the owner when it must.",
        may_write: &[],
        why: "A model of another family checks sensitive changes once; confirmed findings are fixed and ADLC's checks prove the fix.",
        check,
        dispatch: Some(dispatch),
    }
}
fn check(ctx: &CheckCtx) -> Outcome {
    // Second-opinion runs through the harness, as every reviewer does (contract §6,
    // "Review: routes for reviewers"). A pinned gateway key does not change it.
    check_with_provider(ctx, None)
}
pub fn check_with_provider(ctx: &CheckCtx, provider: Option<&dyn Provider>) -> Outcome {
    let result = || -> Result<Action, String> {
        if !ctx.on_done {
            return Ok(match waiting_owner(ctx, "second-opinion")? {
                Some(state) => Action::Owner(
                    state
                        .notice()
                        .unwrap_or_else(|| "Ask the owner to inspect second-opinion.".into()),
                ),
                None => Action::Continue,
            });
        }
        let signals = crate::signals::load(ctx.state_dir).map_err(|r| r.message)?;
        let base = signals
            .as_ref()
            .and_then(|s| s.base.clone())
            .map(Ok)
            .unwrap_or_else(|| {
                adlc_packs::changes::base(ctx.state_dir).map_err(|e| e.to_string())
            })?;
        let reviewers = signals
            .as_ref()
            .map(|s| s.derived.reviewers.clone())
            .unwrap_or_else(adlc_review::reviewers::by_signal);
        let config =
            crate::models::load_for_review(ctx.top, &base, ctx.state_dir).map_err(|r| r.message)?;
        crate::signing::load(ctx.top).map_err(|r| r.message)?;
        // Reviewers and the fixer keep the run's own files as they are.
        let frozen = crate::review_step::frozen_paths(ctx.folder);
        let covered = || crate::review_step::covered_approved(ctx.top, ctx.run, ctx.eval);
        // A tag raises the level only on production code. When the rules cannot be read, every
        // path counts, so the run keeps the raise.
        let production = crate::signals::production_check(ctx.top, ctx.state_dir, &base).ok();
        let fix_size = |from: &str, to: &str| {
            crate::fix_delta::size(ctx.top, ctx.state_dir, &base, ctx.folder, from, to)
        };
        crate::review_step::advance(
            ctx,
            &Context {
                top: ctx.top,
                run_dir: ctx.state_dir,
                run: ctx.run,
                folder: ctx.folder,
                base: &base,
                reviewers,
                may_write: vec!["**".into()],
                frozen,
                changed_checks: crate::build_steps::checks_changed_after_approval(ctx),
                plan_warnings: crate::planning::plan_warnings(ctx),
                deferred_checks: crate::build_steps::deferred_checks(ctx),
                signals: signals.as_ref().map_or_else(Vec::new, |s| s.signals.ids()),
                config: &config,
                provider,
                autofix: run_autofix(ctx),
                covered: Some(&covered),
                production: production
                    .as_ref()
                    .map(|check| check as &dyn Fn(&str) -> bool),
                fix_size: Some(&fix_size),
                eval: ctx.eval.is_some(),
            },
            Kind::SecondOpinion,
            signals.as_ref(),
            None,
        )
    }();
    match result {
        Ok(Action::Pass) => Outcome::Pass,
        Ok(Action::Continue) => Outcome::Continue,
        Ok(Action::Waiting(message)) => Outcome::Waiting { message },
        Ok(Action::StaleVerdict { message, next }) => Outcome::WaitingRefusal { message, next },
        Ok(Action::WaitingForReviewers { message, next }) => {
            adlc_packs::trace::cause("reviewer-not-answered");
            Outcome::WaitingRefusal { message, next }
        }
        Ok(Action::Refused { message, next }) => Outcome::NotReady { message, next },
        Ok(Action::Owner(text)) => handover("second-opinion", text),
        Ok(Action::NotRun)
            if ctx.answers.iter().any(|a| {
                a.question == "not-run-second-opinion"
                    && a.text.trim().eq_ignore_ascii_case("continue")
            }) =>
        {
            Outcome::Pass
        }
        Ok(Action::NotRun) => {
            let reason = terminal(ctx.state_dir, "second-opinion").ok().flatten().and_then(|t| match t.result { adlc_evidence::StepResult::NotRun { reason } => Some(reason), _ => None }).unwrap_or_else(|| "Second-opinion could not run. Configure another model family and its provider key.".into());
            Outcome::Ask {
                questions: vec![Question {
                    id: "not-run-second-opinion".into(),
                    text: format!("{reason} Continue without second-opinion, or stop?"),
                    options: vec!["continue".into(), "stop".into()],
                    recommended: None,
                    reason: None,
                    ..Default::default()
                }],
            }
        }
        Ok(Action::Failed) => {
            let errors = load(ctx.state_dir, "second-opinion")
                .ok()
                .flatten()
                .map_or_else(
                    || "The second-opinion state cannot be read to name the reviewer.".into(),
                    |s| crate::review_step::failed_reviewers(&s.results),
                );
            not_ready(format!(
                "Second-opinion failed: {errors} Call done to retry second-opinion."
            ))
        }
        Err(message) => not_ready(message),
    }
}
fn not_ready(message: String) -> Outcome {
    let next = crate::review_step::action(&message);
    Outcome::NotReady { message, next }
}
pub fn dispatch(ctx: &CheckCtx) -> Option<Dispatch> {
    let handoff = step::dispatch_kind(ctx.state_dir, Kind::SecondOpinion).ok()??;
    Some(Dispatch {
        role: handoff.role,
        model: handoff.model,
        effort: handoff.effort,
        brief: "{request}",
        input: Some(DispatchInput {
            label: "second-opinion handoff",
            text: handoff
                .brief
                .replace("{run}", ctx.run)
                .replace("{folder}", ctx.folder),
            file: handoff.file,
        }),
    })
}
