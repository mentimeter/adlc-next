//! Existing-work fields use the same digest-checked write and seal as other run fields.
use crate::{refusal::Refusal, state, steps::CheckCtx};
use serde_json::{Value, json};

pub fn for_ticket(work: &Value) -> Value {
    let mut value = work.clone();
    value.as_object_mut().unwrap().remove("tree");
    value
}
pub fn prepare(ctx: &CheckCtx) -> Result<(), Refusal> {
    let repo = crate::git::discover(ctx.top)?;
    let st = state::load(&repo.common_dir, ctx.run)?;
    let Some(work) = &st.existing_work else {
        return Ok(());
    };
    let path = ctx
        .top
        .join(format!(".adlc/changes/{}/ticket.json", ctx.run));
    if !path.exists() {
        return Ok(());
    }
    let error = |e: adlc_packs::PackError| Refusal::new("not-ready", e.message, e.next);
    adlc_packs::freeze::verify_planning_ticket(ctx.top, ctx.run, ctx.state_dir).map_err(error)?;
    adlc_packs::freeze::accept_planner_ticket(ctx.top, ctx.run, ctx.state_dir).map_err(error)?;
    let signals = crate::signals::load(ctx.state_dir)?.ok_or_else(|| {
        Refusal::new(
            "signals-state",
            "The run's signals are missing.",
            "Restore signals.json and retry.",
        )
    })?;
    let mut baseline = adlc_packs::freeze::core_run_fields(ctx.state_dir)
        .map_err(error)?
        .unwrap_or(json!({}));
    baseline["existingWork"] = for_ticket(work);
    let expected = adlc_packs::freeze::sealed_ticket_digest(ctx.state_dir).map_err(error)?;
    let steps: Vec<_> = signals
        .derived
        .steps
        .into_iter()
        .filter(|s| s != "pull-request")
        .collect();
    let written = adlc_ticket::set_run_fields(
        &path,
        &json!(signals.signals),
        &steps,
        &signals.derived.size,
        signals
            .signals
            .contains(adlc_signals::SignalId::BehaviorChange)
            || baseline["tests"]["required"] == true,
        Some(&baseline),
        expected.as_deref(),
    )
    .map_err(|e| crate::planning::ticket_write_error(ctx.top, ctx.run, ctx.state_dir, &e))?;
    if let Some(written) = written {
        adlc_packs::freeze::seal_ticket(ctx.top, ctx.run, ctx.state_dir, &written)
            .map_err(error)?;
    }
    if work["intent"]["source"] == "answer"
        && let Some(answer) = st.answers.iter().find(|a| a.question == "D1")
    {
        let expected = adlc_packs::freeze::sealed_ticket_digest(ctx.state_dir).map_err(error)?;
        let written = adlc_ticket::ticket::record_intent_answer_from(
            &path,
            &super::planning_read::question(&work["commitCount"]),
            &answer.text,
            match answer.by {
                state::AnswerBy::Owner => "owner",
                state::AnswerBy::Away => "away",
                state::AnswerBy::Eval => "eval",
            },
            expected.as_deref(),
        )
        .map_err(|e| crate::planning::ticket_write_error(ctx.top, ctx.run, ctx.state_dir, &e))?;
        adlc_packs::freeze::seal_ticket(ctx.top, ctx.run, ctx.state_dir, &written)
            .map_err(error)?;
    }
    Ok(())
}
