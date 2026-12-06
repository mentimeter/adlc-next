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
            answer.by.as_str(),
            expected.as_deref(),
        )
        .map_err(|e| crate::planning::ticket_write_error(ctx.top, ctx.run, ctx.state_dir, &e))?;
        adlc_packs::freeze::seal_ticket(ctx.top, ctx.run, ctx.state_dir, &written)
            .map_err(error)?;
    }
    Ok(())
}

/// `D1` is reserved for the intent answer of an existing-work run, so a planner question may not
/// take it. The refusal names the lowest planner id from `D2` that the run does not use yet.
pub(crate) fn check_reserved_questions(ctx: &CheckCtx) -> Result<(), Refusal> {
    let read = |path: std::path::PathBuf| -> Option<Value> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    };
    let is_existing_work = read(ctx.state_dir.join("state.json"))
        .is_some_and(|state| state.get("existingWork").is_some_and(|w| !w.is_null()));
    if !is_existing_work {
        return Ok(());
    }
    let listed = read(
        ctx.top
            .join(format!(".adlc/changes/{}/questions.json", ctx.run)),
    );
    let ids: Vec<&str> = listed
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|q| q["id"].as_str())
        .collect();
    if !ids.contains(&"D1") {
        return Ok(());
    }
    let used = |id: &str| ids.contains(&id) || ctx.answers.iter().any(|a| a.question == id);
    let free = (2..)
        .map(|n| format!("D{n}"))
        .find(|id| !used(id))
        .expect("an unused id exists");
    Err(Refusal::new(
        "not-ready",
        "questions.json: Question D1 uses an id that is reserved for the intent answer. Planner questions start at D2.",
        format!("Renumber the question to {free}, the next free id, then call done."),
    ))
}
