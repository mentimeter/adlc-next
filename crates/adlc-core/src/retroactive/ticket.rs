//! Retroactive fields use the same digest-checked write and seal as other run fields.
use crate::{refusal::Refusal, state, steps::CheckCtx};
use serde_json::{Value, json};

pub fn for_ticket(work: &Value) -> Value {
    let mut value = work.clone();
    let fields = value.as_object_mut().unwrap();
    fields.remove("tree");
    fields.remove(super::planning_read::QUESTION_FIELD);
    fields.remove(super::planning_read::RUNNER_FIELD);
    value
}
pub fn prepare(ctx: &CheckCtx) -> Result<(), Refusal> {
    let repo = crate::git::discover(ctx.top)?;
    let st = state::load(&repo.common_dir, ctx.run)?;
    let Some(work) = &st.retroactive else {
        return Ok(());
    };
    let path = ctx
        .top
        .join(format!(".adlc/changes/{}/ticket.json", ctx.folder));
    if !path.exists() {
        return Ok(());
    }
    let error = |e: adlc_packs::PackError| Refusal::new("not-ready", e.message, e.next);
    adlc_packs::test_record::verify_planning_ticket(ctx.top, ctx.folder, ctx.state_dir)
        .map_err(error)?;
    adlc_packs::test_record::accept_planner_ticket(ctx.top, ctx.folder, ctx.state_dir)
        .map_err(error)?;
    let signals = crate::signals::load(ctx.state_dir)?.ok_or_else(|| {
        Refusal::new(
            "signals-state",
            "The run's signals are missing.",
            "Restore signals.json and retry.",
        )
    })?;
    let mut baseline = adlc_packs::test_record::core_run_fields(ctx.state_dir)
        .map_err(error)?
        .unwrap_or(json!({}));
    baseline["retroactive"] = for_ticket(work);
    let expected = adlc_packs::test_record::sealed_ticket_digest(ctx.state_dir).map_err(error)?;
    let steps: Vec<_> = signals
        .derived
        .steps
        .into_iter()
        .filter(|s| s != "pull-request")
        .collect();
    let written = adlc_ticket::set_run_fields(
        &path,
        &crate::signals::ticket_signals(&signals.signals),
        &steps,
        &signals.derived.size,
        signals
            .signals
            .contains(adlc_signals::SignalId::BehaviorChange)
            || baseline["tests"]["required"] == true,
        Some(&baseline),
        expected.as_deref(),
    )
    .map_err(|e| crate::planning::ticket_write_error(ctx.top, ctx.folder, ctx.state_dir, &e))?;
    if let Some(written) = written {
        adlc_packs::test_record::seal_ticket(ctx.top, ctx.folder, ctx.state_dir, &written)
            .map_err(error)?;
    }
    if work["intent"]["source"] == "answer"
        && let Some(answer) = st.answers.iter().find(|a| a.question == "D1")
    {
        let expected =
            adlc_packs::test_record::sealed_ticket_digest(ctx.state_dir).map_err(error)?;
        // A run that asked before the core kept the asked text gets the question without
        // commit subjects.
        let asked = work[super::planning_read::QUESTION_FIELD]
            .as_str()
            .map_or_else(
                || super::planning_read::question(&work["commitCount"], &[], None, None),
                str::to_owned,
            );
        let written = adlc_ticket::ticket::record_intent_answer_from(
            &path,
            &asked,
            &answer.text,
            answer.by.as_str(),
            expected.as_deref(),
        )
        .map_err(|e| crate::planning::ticket_write_error(ctx.top, ctx.folder, ctx.state_dir, &e))?;
        adlc_packs::test_record::seal_ticket(ctx.top, ctx.folder, ctx.state_dir, &written)
            .map_err(error)?;
    }
    Ok(())
}

/// `D1` is reserved for the intent answer of a retroactive run, so a planner question may not
/// take it. Runs the reserved-id rule for a plan step.
pub(crate) fn check_reserved_questions(ctx: &CheckCtx) -> Result<(), Refusal> {
    let is_retroactive = std::fs::read(ctx.state_dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|state| state.get("retroactive").is_some_and(|w| !w.is_null()));
    reserved_question_ids(ctx.top, ctx.folder, is_retroactive, ctx.answers)
}

/// Refuses a `questions.json` entry with id `D1` in a retroactive run. The refusal names the
/// lowest planner id from `D2` that the run does not use yet.
pub(crate) fn reserved_question_ids(
    top: &std::path::Path,
    folder: &str,
    is_retroactive: bool,
    answers: &[state::Answer],
) -> Result<(), Refusal> {
    if !is_retroactive {
        return Ok(());
    }
    let listed: Option<Value> = adlc_evidence::run_data::read_run_file(
        &top.join(format!(".adlc/changes/{folder}")),
        "questions.json",
    )
    .and_then(|bytes| serde_json::from_slice(&bytes).ok());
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
    let used = |id: &str| ids.contains(&id) || answers.iter().any(|a| a.question == id);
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
