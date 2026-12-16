//! Thin workflow adapter; the review crate owns packets and checks.
use crate::state::Question;
use crate::steps::{CheckCtx, Dispatch, DispatchInput, Outcome, Step};
use adlc_models::Provider;
use adlc_review::step::{self, Action, Context, Kind};

macro_rules! review_loop {
    () => {
        "Commit only the mayWrite paths it changed, with `git add -- <paths>` and then `git commit -m \"Review\" -- <paths>`, each run alone from the repository root. Call done again, and repeat until the review passes. If done reports uncommitted-changes, commit those paths the same way and call done again. Relay only the owner questions that done returns, without deciding them yourself. If a subagent asks for leave or says it cannot finish, do not wait in chat: call done again, and done asks the owner when it must."
    };
}
const REVIEW_LOOP: &str = review_loop!();

/// The review instruction for the phase that the saved review state is in.
/// `None` keeps the step's start instruction: no review has started yet.
pub(crate) fn phase_instruction(dir: &std::path::Path) -> Option<String> {
    use adlc_review::state::Phase;
    let state = adlc_review::state::load(dir).ok().flatten()?;
    let lead = match state.phase {
        Phase::Reviewing => {
            "The review has started. Call done to run this round's reviewers. If done returns a dispatch, run it exactly as given in a fresh-context subagent."
        }
        Phase::Answering => {
            "Reviewers are waiting. Run the reviewer dispatch exactly as given in a fresh-context subagent. Do not change code yourself."
        }
        Phase::Verifying => {
            "Reviewers raised findings. Run the verifier dispatch exactly as given in a fresh-context subagent. It changes no code and writes one verdict for each finding."
        }
        Phase::Fixing => {
            "The verifier confirmed findings. Run the fixer dispatch exactly as given in a fresh-context subagent. Review then checks only the fix."
        }
        Phase::Owner => {
            return Some(
                "The review needs an owner decision. Relay the owner question in this packet without deciding it yourself, then follow the next packet. If the packet has no question, call done. Do not dispatch a reviewer, the verifier or the fixer.".into(),
            );
        }
        Phase::Passed
            if adlc_review::step::eval_waits(dir, adlc_review::step::Kind::Review)
                .unwrap_or(false) =>
        {
            "The review passed, and the review eval of this change to team rules waits for reviewer trials. Dispatch every entry as given, each in a fresh-context subagent. Do not change code yourself."
        }
        Phase::Passed => {
            return Some(
                "The last review round passed. Call done: the core records the pass, or reviews only code that changed since. Do not dispatch a reviewer, the verifier or the fixer before done returns a dispatch.".into(),
            );
        }
        Phase::NotRun => {
            return Some(
                "The review could not run. Relay the owner question in this packet without deciding it yourself, then follow the next packet.".into(),
            );
        }
    };
    Some(format!("{lead} {REVIEW_LOOP}"))
}

pub fn step() -> Step {
    Step {
        id: "review",
        instruction: concat!(
            "Call done to start the review. When done returns a dispatch, run it exactly as given in a fresh-context subagent: a reviewer, the verifier or the fixer. ",
            review_loop!()
        ),
        may_write: &[],
        why: "Independent reviewers check the change once; confirmed findings are fixed and the core's checks prove the fix.",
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
    check_with_privacy(
        ctx,
        route.provider.as_ref().map(|p| p as &dyn Provider),
        privacy_requested(),
    )
}

pub(crate) fn privacy_requested() -> bool {
    std::env::var_os(adlc_models::GatewayProvider::PRIVACY_ENV)
        .is_some_and(|value| !value.is_empty())
}

pub(crate) fn privacy_refusal() -> crate::refusal::Refusal {
    crate::refusal::Refusal::new(
        "review-privacy",
        "Gateway privacy is requested, but reviewer harness calls are not verified.",
        "Ask the owner to stop this run and start a new one with a protected direct gateway route. A queued harness review cannot be resumed safely.",
    )
}

pub fn check_with_provider(ctx: &CheckCtx, provider: Option<&dyn Provider>) -> Outcome {
    check_with_privacy(ctx, provider, false)
}

/// A privacy request cannot use or accept a reviewer harness handoff.
pub fn check_with_privacy(
    ctx: &CheckCtx,
    provider: Option<&dyn Provider>,
    privacy: bool,
) -> Outcome {
    if privacy && ctx.on_done {
        let queued = adlc_review::state::load(ctx.state_dir)
            .ok()
            .flatten()
            .is_some_and(|state| state.phase == adlc_review::state::Phase::Answering);
        if provider.is_none() || queued {
            return Outcome::Refused(privacy_refusal());
        }
    }
    let result = || -> Result<Action, String> {
        if !ctx.on_done {
            return Ok(
                match crate::second_opinion_step::waiting_owner(ctx, "review")? {
                    Some(state) => Action::Owner(
                        state
                            .owner_reason
                            .unwrap_or_else(|| "Review needs the owner.".into()),
                    ),
                    None => Action::Continue,
                },
            );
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
        let frozen = frozen_paths(ctx.folder);
        let may_write = vec!["**".into()];
        let signal_ids = signals.as_ref().map_or_else(Vec::new, |s| s.signals.ids());
        let plan = approved_plan(ctx.top, ctx.run, ctx.eval);
        advance(
            ctx,
            &Context {
                top: ctx.top,
                run_dir: ctx.state_dir,
                run: ctx.run,
                folder: ctx.folder,
                base: &base,
                reviewers,
                may_write,
                frozen,
                changed_checks: crate::build_steps::checks_changed_after_approval(ctx),
                signals: signal_ids,
                config: &config,
                provider,
                autofix: crate::second_opinion_step::run_autofix(ctx),
            },
            Kind::Review,
            signals.as_ref(),
            plan.as_ref(),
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
        Ok(Action::Owner(text)) => crate::second_opinion_step::handover("review", text),
        Ok(Action::NotRun) if ctx.answers.iter().any(|a| a.question == "not-run-review" && a.text.trim().eq_ignore_ascii_case("continue")) => Outcome::Pass,
        Ok(Action::NotRun) => Outcome::Ask { questions: vec![Question { id: "not-run-review".into(), text: "Review could not run without a provider key. Continue without review, or stop and configure the provider?".into(), options: vec!["continue".into(), "stop".into()], recommended: None, reason: None, ..Default::default() }] },
        Ok(Action::Failed) => {
            let failed = adlc_review::state::load(ctx.state_dir).ok().flatten().map_or_else(|| "The review state cannot be read to name them.".into(), |state| failed_reviewers(&state.results));
            not_ready(format!("Reviewers failed: {failed} Successful reviewers are saved. Call done to retry only failed reviewers."))
        },
        Err(message) => not_ready(message),
    }
}
/// Names every failed reviewer, with its saved error when there is one.
pub(crate) fn failed_reviewers(results: &[adlc_review::run::ReviewResult]) -> String {
    results
        .iter()
        .filter(|r| matches!(r.status, adlc_review::run::Status::Failed) || r.error.is_some())
        .map(|r| match r.error.as_deref().map(str::trim) {
            Some(error) if !error.is_empty() => format!("{}: {error}", r.id),
            _ => format!("{}: no error text was saved.", r.id),
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn approved_plan(
    top: &std::path::Path,
    run: &str,
    mode: Option<&crate::eval::EvalMode>,
) -> Option<adlc_ticket::approval::Covered> {
    let plan = crate::planning::covered_plan(top, run).ok()?;
    (plan.changed_tests.is_some()
        && crate::planning::has_approval_for_digest(top, run, mode, &plan.hash()).ok()?)
    .then_some(plan)
}

pub(crate) fn advance(
    ctx: &CheckCtx,
    review: &Context,
    kind: Kind,
    signals: Option<&crate::signals::RunSignals>,
    approved_plan: Option<&adlc_ticket::approval::Covered>,
) -> Result<Action, String> {
    let (reopen, run_config) = if let Some(signals) = signals {
        let st = crate::state::load_from_dir(ctx.state_dir, ctx.run).map_err(|e| e.message)?;
        let steps = &signals.derived.steps;
        (
            crate::signals::build_after_review(steps, st.open)
                && steps.iter().take(st.open).any(|id| id == kind.id()),
            steps
                .iter()
                .take(st.open)
                .any(|id| id == "build")
                .then_some(ctx.state_dir),
        )
    } else {
        (false, None)
    };
    let check_tests = |round: u8, paths: &[String]| -> Result<(), String> {
        let Some(selected) = adlc_packs::config::select_review_tests(
            ctx.top,
            run_config.map_or(
                adlc_packs::config::At::Worktree,
                adlc_packs::config::At::Run,
            ),
            paths,
        )
        .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        crate::state::append_log(
            ctx.state_dir,
            &serde_json::json!({
                "event":"review-test-scope", "ts":crate::engine::now_millis(),
                "step":kind.id(), "round":round, "full":selected.full,
                "commands":selected.commands.iter().map(|c| adlc_review::scrub::evidence_text(c)).collect::<Vec<_>>(),
            }),
        )
        .map_err(|e| format!("Cannot log the review test commands: {e}. Make the run folder writable, then call done."))?;
        adlc_packs::steps::review_tests(
            &crate::build_steps::pack_context(ctx),
            kind.id(),
            &selected.commands,
        )
        .map_err(|e| {
            format!(
                "{} Fix the code or test setup without editing .adlc/config.json, spec.md or ticket.json, commit the fix, then call done.",
                adlc_review::scrub::evidence_text(&e.message)
            )
        })
    };
    step::advance_with_dispatch_proof(
        review,
        kind,
        approved_plan,
        reopen,
        &check_tests,
        reports_dispatch(ctx.state_dir),
    )
}

/// Whether the run's harness reports the holder's subagent calls: it has a tool hook and
/// subagents. Only then can the core ask for such a call before it takes a reviewer answer
/// or a verdict file.
fn reports_dispatch(state_dir: &std::path::Path) -> bool {
    std::fs::read(state_dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|state| {
            state["capabilities"]["toolHook"] == true && state["capabilities"]["subagents"] == true
        })
}

fn not_ready(message: String) -> Outcome {
    let next = action(&message);
    Outcome::NotReady { message, next }
}
/// The recovery action of a review error: its last sentence. Review errors
/// name the problem first and end with the action to take.
pub(crate) fn action(message: &str) -> String {
    let message = message.trim();
    let body = message.strip_suffix('.').unwrap_or(message);
    match body.rfind(". ") {
        Some(at) => message[at + 2..].trim().to_string(),
        None => message.to_string(),
    }
}
pub fn dispatch(ctx: &CheckCtx) -> Option<Dispatch> {
    let handoff = step::dispatch(ctx.state_dir).ok()??;
    Some(Dispatch {
        role: handoff.role,
        model: handoff.model,
        effort: None,
        brief: "{request}",
        input: Some(DispatchInput {
            label: "review handoff",
            text: handoff
                .brief
                .replace("{run}", ctx.run)
                .replace("{folder}", ctx.folder),
            file: handoff.file,
        }),
    })
}
/// Every reviewer dispatch of the round that waits for answers, for `review` or
/// `second-opinion`. The agent dispatches them in parallel (contract §6, "Review: routes for
/// reviewers").
pub fn reviewer_dispatches(ctx: &CheckCtx, step_id: &str) -> Vec<Dispatch> {
    let label = if step_id == "second-opinion" {
        "second-opinion handoff"
    } else {
        "review handoff"
    };
    step::reviewer_dispatches_kind(ctx.state_dir, step::Kind::for_step(step_id))
        .unwrap_or_default()
        .into_iter()
        .map(|handoff| Dispatch {
            role: handoff.role,
            model: handoff.model,
            effort: None,
            brief: "{request}",
            input: Some(DispatchInput {
                label,
                text: handoff
                    .brief
                    .replace("{run}", ctx.run)
                    .replace("{folder}", ctx.folder),
                file: handoff.file,
            }),
        })
        .collect()
}
pub fn may_write(ctx: &CheckCtx) -> Vec<String> {
    step::may_write(ctx.state_dir, ctx.folder).unwrap_or_default()
}

pub(crate) fn why(
    top: &std::path::Path,
    dir: &std::path::Path,
    id: &str,
    run: &str,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<serde_json::Value, crate::refusal::Refusal> {
    use crate::refusal::Refusal;
    use adlc_review::choose::{Choice, Reason};
    if !adlc_review::reviewers::all()
        .iter()
        .any(|spec| spec.id == id)
    {
        return Err(Refusal::new(
            "unknown-reviewer",
            format!("`{id}` is not a reviewer."),
            format!(
                "Ask about one of: {}.",
                adlc_review::reviewers::all()
                    .iter()
                    .map(|s| format!("reviewer.{}", s.id))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    // Review-crate messages must use exactly "retry done" or "call done"
    // for the preview's retry-verb rewrite to work.
    let failure = |message: String| {
        Refusal::new(
            "review-state",
            message
                .replace("retry done", "retry why")
                .replace("call done", "call why"),
            "Follow the named recovery action, then retry why.",
        )
    };
    let (choices, selected) = match adlc_review::state::load(dir).map_err(failure)? {
        Some(state) => {
            let mut choices = state.chosen;
            // Older run files have no reasons. Do not re-evaluate their rules.
            if choices.is_empty() {
                choices = state
                    .reviewers
                    .iter()
                    .chain(state.history.iter().chain(&state.results).map(|r| &r.id))
                    .map(|id| Choice {
                        reviewer: id.clone(),
                        reasons: vec![Reason::Listed],
                    })
                    .collect();
            }
            (choices, "chosen")
        }
        None => {
            let signals = crate::signals::load(dir)?;
            if signals
                .as_ref()
                .is_some_and(|s| !s.derived.steps.iter().any(|step| step == "review"))
            {
                return Ok(
                    serde_json::json!({"ok":true,"reviewer":id,"state":"not-chosen","reasons":[]}),
                );
            }
            let base = signals
                .as_ref()
                .and_then(|s| s.base.clone())
                .map(Ok)
                .unwrap_or_else(|| adlc_packs::changes::base(dir).map_err(|e| e.to_string()))
                .map_err(failure)?;
            let listed = signals
                .as_ref()
                .map(|s| adlc_review::reviewers::select(&s.signals))
                .unwrap_or_else(adlc_review::reviewers::by_signal);
            let ids = signals.map_or_else(Vec::new, |s| s.signals.ids());
            // Preview builds Git objects with a temporary index so it uses the
            // same snapshot as review. The worktree and real index stay unchanged.
            let tree = adlc_review::snapshot::tree(top).map_err(failure)?;
            let mut choices =
                adlc_review::choose::choose(top, &base, &tree, &listed, &ids).map_err(&failure)?;
            if let Some(plan) = approved_plan(top, run, mode) {
                let paths = adlc_review::snapshot::paths(top, &base, &tree).map_err(&failure)?;
                adlc_review::choose::include_approved_tests(
                    top,
                    &base,
                    &tree,
                    &mut choices,
                    &paths,
                    &plan,
                )
                .map_err(failure)?;
            }
            adlc_review::choose::include_mutation_explanations(top, run, &mut choices);
            (choices, "would-run")
        }
    };
    let choice = choices.iter().find(|c| c.reviewer == id);
    Ok(
        serde_json::json!({"ok":true,"reviewer":id,"state":if choice.is_some() { selected } else { "not-chosen" },"reasons":choice.map_or(&[][..], |c| c.reasons.as_slice())}),
    )
}

/// Add the review's frozen paths that the list does not hold yet.
pub(crate) fn frozen_paths(folder: &str) -> Vec<String> {
    vec![
        ".adlc/config.json".into(),
        format!(".adlc/changes/{folder}/spec.md"),
        format!(".adlc/changes/{folder}/ticket.json"),
    ]
}

#[cfg(test)]
mod tests {
    use adlc_review::run::{ReviewResult, Status};

    fn result(id: &str, status: Status, error: Option<&str>) -> ReviewResult {
        ReviewResult {
            id: id.into(),
            model: "synthetic/model".into(),
            same_family: false,
            assumed_family: false,
            status,
            findings: vec![],
            error: error.map(Into::into),
            harness: false,
        }
    }

    #[test]
    fn failure_message_names_failed_reviewers_without_error_text() {
        let results = [
            result("correctness", Status::Failed, None),
            result("tests", Status::Failed, Some("  ")),
            result("security", Status::Passed, None),
        ];
        assert_eq!(
            super::failed_reviewers(&results),
            "correctness: no error text was saved. tests: no error text was saved."
        );
    }

    #[test]
    fn review_refusal_next_is_the_concrete_action() {
        for (message, next) in [
            (
                "Verdict F1 has an empty checked path or command. Name each path read in review-verdicts.json, then call done.",
                "Name each path read in review-verdicts.json, then call done.",
            ),
            (
                "Reviewers failed: correctness: Timed out. Successful reviewers are saved. Call done to retry only failed reviewers.",
                "Call done to retry only failed reviewers.",
            ),
            (
                "Restore the run state and retry done.",
                "Restore the run state and retry done.",
            ),
        ] {
            assert_eq!(super::action(message), next);
        }
    }
}
