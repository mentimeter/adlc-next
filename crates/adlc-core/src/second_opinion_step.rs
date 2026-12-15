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

/// The model route of a review-like step, from the run's pinned routes.
pub(crate) fn pinned_review_route(
    ctx: &CheckCtx,
) -> Result<crate::routes::ReviewRoute, crate::refusal::Refusal> {
    let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
    crate::routes::review_route(ctx.run, st.routes.as_ref(), ctx.eval.is_some() || st.eval)
}
pub fn load(dir: &Path, id: &str) -> adlc_review::Result<Option<adlc_review::state::State>> {
    adlc_review::state::load_kind(dir, Kind::for_step(id))
}
pub fn terminal(dir: &Path, id: &str) -> adlc_review::Result<Option<step::Terminal>> {
    step::terminal_kind(dir, Kind::for_step(id))
}
pub fn may_write(ctx: &CheckCtx, id: &str) -> Vec<String> {
    step::may_write_kind(ctx.state_dir, ctx.run, Kind::for_step(id)).unwrap_or_default()
}

/// The owner's answer that grants one more round after the rounds limit.
pub const ANOTHER_ROUND: &str = "another round";

/// The `confirm` kind through which the owner accepts or restarts a review wait.
pub const CONFIRM_KIND: &str = "review-handover";

/// The next action when an agent tries to accept or restart a review wait.
pub(crate) fn owner_only_next(step: &str) -> String {
    format!(
        "Only the owner can accept or restart {step}. Call confirm with kind `{CONFIRM_KIND}` and params `{{\"answer\":\"accept\"}}` or `{{\"answer\":\"restart\"}}`, then show confirmPage unchanged. Otherwise relay the open question's options to the owner."
    )
}

pub(crate) fn handover_id(id: &str) -> String {
    format!("handover-{id}")
}

/// How many rounds the owner granted for a review-like step. The review state
/// counts the grants it applied, so each answer grants one round only.
pub(crate) fn granted_rounds(ctx: &CheckCtx, id: &str) -> usize {
    let question = handover_id(id);
    ctx.answers
        .iter()
        .filter(|a| a.question == question && a.text.trim().eq_ignore_ascii_case(ANOTHER_ROUND))
        .count()
}

/// Outside `done`: an owner handover still waits, unless the owner granted
/// another round that the next `done` starts.
pub(crate) fn waiting_owner(
    ctx: &CheckCtx,
    id: &str,
) -> adlc_review::Result<Option<adlc_review::state::State>> {
    Ok(load(ctx.state_dir, id)?.filter(|state| {
        state.waiting_owner() && !state.round_grant_pending(granted_rounds(ctx, id))
    }))
}

/// On `done`: apply a pending owner grant before the step advances.
pub(crate) fn apply_grant(ctx: &CheckCtx, id: &str) -> adlc_review::Result<bool> {
    step::grant_round_kind(ctx.state_dir, Kind::for_step(id), granted_rounds(ctx, id))
}

/// The owner question of a review-like step. Only the rounds limit offers
/// another round; every other handover can only stop.
pub(crate) fn handover(ctx: &CheckCtx, id: &str, text: String) -> Outcome {
    let state = load(ctx.state_dir, id).ok().flatten();
    let at_limit = state.as_ref().is_some_and(|state| state.at_rounds_limit());
    let fix_after_accept = state.as_ref().is_some_and(|state| state.fix_after_accept);
    let (text, options) = if at_limit {
        (
            format!(
                "{text} Reply `{ANOTHER_ROUND}` to raise the rounds limit by one and re-review the last fix, or `stop` to stop the run."
            ),
            vec![ANOTHER_ROUND.into(), "stop".into()],
        )
    } else {
        (text, vec!["stop".into()])
    };
    let accept = if fix_after_accept {
        format!(
            "accept the dismissal, which sends the confirmed findings to the fixer, and {id} then checks the fix"
        )
    } else {
        format!("accept this outcome, which passes {id} with a needs-attention statement")
    };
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
        }],
    }
}
pub fn step() -> Step {
    Step {
        id: "second-opinion",
        instruction: "Call done for an independent whole-change second opinion. Dispatch the verifier or fresh-context fixer exactly as given. Commit second-opinion-verdicts.json and any fix before calling done. Relay only the owner questions that done returns, without deciding them yourself. If a subagent asks for leave or says it cannot finish, do not wait in chat: call done again, and done asks the owner when it must.",
        may_write: &[],
        why: "A model of another family checks sensitive changes; confirmed findings are fixed and the fix is re-reviewed.",
        check,
        dispatch: Some(dispatch),
    }
}
fn check(ctx: &CheckCtx) -> Outcome {
    // The provider comes from the run's pinned routes, never from the live environment
    // alone (contract §8, "Route variables").
    let route = match crate::second_opinion_step::pinned_review_route(ctx) {
        Ok(route) => route,
        Err(refusal) => return Outcome::Refused(refusal),
    };
    check_with_provider(ctx, route.provider.as_ref().map(|p| p as &dyn Provider))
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
            .map(|s| adlc_review::reviewers::select(&s.signals))
            .unwrap_or_else(adlc_review::reviewers::by_signal);
        let config = crate::models::load_at_base(ctx.top, &base).map_err(|r| r.message)?;
        crate::signing::load(ctx.top).map_err(|r| r.message)?;
        // Reviewers and the fixer keep the run's own files as they are.
        let frozen = crate::review_step::frozen_paths(ctx.run);
        apply_grant(ctx, "second-opinion")?;
        crate::review_step::advance(
            ctx,
            &Context {
                top: ctx.top,
                run_dir: ctx.state_dir,
                run: ctx.run,
                base: &base,
                reviewers,
                may_write: vec!["**".into()],
                frozen,
                changed_checks: crate::build_steps::checks_changed_after_approval(ctx),
                signals: signals.as_ref().map_or_else(Vec::new, |s| s.signals.ids()),
                config: &config,
                provider,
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
            Outcome::WaitingRefusal { message, next }
        }
        Ok(Action::Refused { message, next }) => Outcome::NotReady { message, next },
        Ok(Action::Owner(text)) => handover(ctx, "second-opinion", text),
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
        model: None,
        effort: None,
        brief: "{request}",
        input: Some(DispatchInput {
            label: "second-opinion handoff",
            text: handoff.brief.replace("{run}", ctx.run),
            file: handoff.file,
        }),
    })
}
