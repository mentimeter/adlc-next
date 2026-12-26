//! The end of a run at a failure that the agent could not fix after planning (contract §7.2,
//! "Rules for `done`: an unresolved end"). The core asks the owner no question. It logs the
//! failure, keeps the commits and the run folder, and ends the run with a report for the owner.
use crate::engine::{FLAIL_LIMIT, handover, now_millis};
use crate::git::Repo;
use crate::state::{self, RefusalFacts, RunState, RunStatus};
use crate::stop_point::Ending;
use serde_json::json;

/// The `policy` of the `stopped` value of a run that the core ended at an unresolved failure.
const POLICY: &str = "unresolved";

/// The report of the run, when the core ended it at an unresolved failure.
pub(crate) fn report_of(st: &RunState) -> Option<&str> {
    let stopped = st.stopped.as_ref()?;
    (st.status == RunStatus::Stopped && stopped["by"] == "core" && stopped["policy"] == POLICY)
        .then(|| stopped["report"].as_str())
        .flatten()
}

/// The step ids of the run after the open step: the steps that do not run when the run ends.
fn later_steps(repo: &Repo, st: &RunState) -> Vec<String> {
    state::step_ids(&state::run_dir(&repo.common_dir, &st.run))
        .map(|ids| ids.into_iter().skip(st.open + 1).collect())
        .unwrap_or_default()
}

/// The owner's report of the end at `step`, as a shaped note. `message` and `facts` are the
/// step's last counted refusal. It names one recommended action, because the run asks none.
fn report(
    repo: &Repo,
    st: &RunState,
    step: &str,
    message: &str,
    facts: &RefusalFacts,
    ending: &Ending,
) -> crate::owner_message::OwnerNote {
    let limit = ending.limit;
    let rounds = limit.map_or_else(
        || format!("ADLC had already given the agent {FLAIL_LIMIT} more tries at this step."),
        crate::stop_point::limit_sentence,
    );
    let cost = ending
        .cost_note
        .as_ref()
        .map(|note| format!(" {note}"))
        .unwrap_or_default();
    let intro = ending.intro.clone().unwrap_or_else(|| {
        format!(
            "The run ended at step `{step}`. {} {rounds}{cost} So it ended the run, and it asks you nothing.",
            handover::tries_sentence(step, facts.cause.as_deref(), FLAIL_LIMIT)
        )
    });
    let mut note = handover::report_note(&intro, message, facts);
    let later = later_steps(repo, st);
    if !later.is_empty() {
        let names: Vec<String> = later.iter().map(|id| format!("`{id}`")).collect();
        note = note.detail(format!("These steps did not run: {}.", names.join(", ")));
    }
    note = note.detail(format!(
        "No check passed. Step `{step}` has no pass, and the failed check stays failed."
    ));
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if let Some(pull) = crate::pull_request_step::early_draft::pull(&dir) {
        note = note.detail(format!(
            "The draft pull request #{} stays open: {}",
            pull.number, pull.url
        ));
    }
    note = note
        .detail(crate::restart::stop_details(repo, &st.run))
        .detail("Other options: fix the failure yourself, commit the fix, and start a new run. A resumed run refuses a branch that changed after the end.")
        .action(crate::owner_message::OwnerAction::command(
            format!("adlc-next resume --run {}", st.run),
            format!(
                "to give the agent another try, run `adlc-next resume --run {}` in a terminal.",
                st.run
            ),
        ));
    note.finish("unresolved.report")
}

/// Ends the open run `st` at `step`, whose tries ran out again after the automatic retry.
/// `code`, `message` and `facts` are the step's last counted refusal. Returns the owner's
/// report. The run log gets `unresolved` first: when it cannot be written, the run stays open
/// and the error returns.
pub(crate) fn end(
    repo: &Repo,
    st: &mut RunState,
    step: &str,
    code: &str,
    message: &str,
    facts: &RefusalFacts,
    ending: &Ending,
) -> std::io::Result<String> {
    let report = report(repo, st, step, message, facts, ending);
    let report = report.render();
    let limit_key = ending.limit.map(|limit| limit.key);
    let dir = state::run_dir(&repo.common_dir, &st.run);
    state::append_log(
        &dir,
        &json!({"ts":now_millis(),"event":"unresolved","by":"core","step":step,"code":code,"cause":facts.cause,"tests":facts.tests,"notRun":later_steps(repo, st),"limit":limit_key}),
    )?;
    st.status = RunStatus::Stopped;
    st.mark_stopped(Some(step.to_owned()));
    st.stopped = Some(json!({
        "by": "core",
        "moment": step,
        "policy": POLICY,
        "question": null,
        "limit": limit_key,
        "reason": format!("The agent could not fix a failure at step `{step}` after its automatic rounds."),
        "report": report,
    }));
    st.questions.clear();
    Ok(report)
}
