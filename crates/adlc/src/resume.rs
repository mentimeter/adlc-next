//! The owner resumes a stopped run in a terminal, or on ADLC's page with `confirm` kind
//! `resume` (contract §7.1, "Resume a stopped run: `adlc-next resume`").
//!
//! A resumption opens the step that the run stopped at again, as a `retry` answer does. It
//! carries no result over: the agent calls `done` for that step, and the step's checks run again
//! in full. Before the owner confirms, and again under the run lock, ADLC checks that the
//! run, its branch and this core still match the stop. When they do not, it refuses and names
//! what needs attention.
use crate::{
    engine::persist,
    git::Repo,
    refusal::Refusal,
    state::{self, Resume, RunState, RunStatus, WaitingFor},
    steps::StepTable,
};
use serde_json::{Value, json};
use std::path::Path;

/// The word the owner types to resume the run.
pub const CONFIRM_WORD: &str = "resume";

pub trait Confirm {
    /// Shows `text` and returns true only when the owner typed [`CONFIRM_WORD`].
    fn confirm(&mut self, text: &str) -> bool;
}

/// The next action for a call on a stopped run. An owner's stop offers the resume page first
/// and names the terminal command only when the owner asks; an eval stop names only a new run,
/// because an eval run never resumes.
pub(crate) fn stopped_next(st: &RunState) -> String {
    if st.eval {
        return "Call start <request> to begin a new run.".into();
    }
    format!(
        "Tell the owner that run {run} is stopped. To continue it, offer the resume page: the owner confirms kind resume with params.run `{run}` on ADLC's page in an OpenCode chat. Give the terminal command `adlc-next resume --run {run}` only when the owner asks. To begin again, call start <request>.",
        run = st.run
    )
}

/// The sentence of a stopped run's packet that names the resumption.
pub(crate) fn resume_sentence(st: &RunState) -> String {
    format!(
        "To continue it, offer the resume page: the owner confirms kind resume with params.run `{run}` on ADLC's page in an OpenCode chat. Give the terminal command `adlc-next resume --run {run}` only when the owner asks.",
        run = st.run
    )
}

/// What a resumption keeps, for the `stop` choice of a handover.
pub(crate) fn stop_keeps() -> &'static str {
    "The commits stay on the branch, and you can resume the run later."
}

/// What the `stop` choice of a handover does.
pub(crate) fn stop_effect(_run: &str) -> String {
    format!("end the run. {}", stop_keeps())
}

/// The text of a handover of run `run` whose `stop` choice names the resumption. A text that
/// names it already stays as it is. Otherwise the sentence follows each `end the run.` and
/// `ends the run.`, and a text without these phrases gets it as a last paragraph. A handover
/// without a `stop` choice stays as it is.
pub(crate) fn name_resume_at_stop(text: String, options: &[String], _run: &str) -> String {
    if !options.iter().any(|option| option == "stop")
        || text.contains("resume the run later")
        || text.contains("resume this run later")
    {
        return text;
    }
    let keeps = stop_keeps();
    let mut named = text;
    let mut found = false;
    for end in ["end the run.", "ends the run."] {
        if named.contains(end) {
            named = named.replace(end, &format!("{end} {keeps}"));
            found = true;
        }
    }
    if found {
        return named;
    }
    if let Some(at) = named.rfind("\n\n</details>") {
        let mut out = named;
        out.insert_str(at, &format!("\n\nA `stop` ends the run. {keeps}"));
        return out;
    }
    format!("{}\n\nA `stop` ends the run. {keeps}", named.trim_end())
}

/// The refusal of a call that needs an open run, on the stopped run `st`.
pub(crate) fn stopped_refusal(st: &RunState) -> Refusal {
    Refusal::new(
        "run-stopped",
        if st.stopped.as_ref().is_some_and(|s| s["by"] == "eval") {
            "The eval policy stopped this run."
        } else if crate::unresolved::report_of(st).is_some() {
            "ADLC ended this run at a failure that the agent could not fix."
        } else {
            "The owner stopped this run."
        },
        stopped_next(st),
    )
}

fn refuse(code: &'static str, message: String, next: impl Into<String>) -> Refusal {
    Refusal::new(code, message, next).for_owner()
}

/// Resumes the stopped run `run`, or the run of this branch, after the owner confirms.
pub fn resume(
    repo: &Repo,
    table: &StepTable,
    run: Option<&str>,
    confirm: &mut dyn Confirm,
) -> Result<Value, Refusal> {
    resume_from(repo, table, run, confirm, Source::Terminal)
}

/// Where the owner confirmed a resumption.
pub(crate) enum Source<'a> {
    Terminal,
    /// The owner confirmed on the dashboard's own page, which their `adlc-next dashboard`
    /// command opened.
    Dashboard,
    /// ADLC's page of `confirm` kind `resume`, clicked in chat `session`. `current` runs
    /// under the run lock and refuses a page that is no longer current.
    Page {
        session: &'a str,
        current: &'a mut dyn FnMut() -> Result<(), Refusal>,
    },
}

/// The checks, the owner's confirmation and the resumption, for every source.
pub(crate) fn resume_from(
    repo: &Repo,
    table: &StepTable,
    run: Option<&str>,
    confirm: &mut dyn Confirm,
    source: Source<'_>,
) -> Result<Value, Refusal> {
    let st = select(repo, run)?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let notice = check(repo, &st)?;
    let step = st
        .stopped_step
        .clone()
        .or_else(|| state::step_id(&dir, st.open));
    if !confirm.confirm(&prompt(repo, &st, step.as_deref())) {
        return Err(refuse(
            "resume-cancelled",
            format!("Run {} stays stopped.", st.run),
            "Run adlc-next resume again and type resume to confirm.",
        ));
    }
    let _lock = state::lock(&dir)?;
    let mut st = state::load(&repo.common_dir, &st.run)?;
    // Under the lock, the facts that the owner confirmed must still hold.
    check(repo, &st)?;
    // The step table that this core holds must still fit the run (contract §13).
    table.check_binding(&dir).map_err(Refusal::for_owner)?;
    let mut open = st.clone();
    open.status = RunStatus::Open;
    crate::base_move::check_run(repo, &dir, &open).map_err(Refusal::for_owner)?;
    let request = match source {
        Source::Terminal => {
            json!({"op":"resume","session":"cli","run":st.run,"source":"terminal"})
        }
        Source::Dashboard => {
            json!({"op":"resume","session":"dashboard","run":st.run,"source":"dashboard"})
        }
        Source::Page { session, current } => {
            current()?;
            json!({"op":"resume","session":session,"run":st.run,"source":"page"})
        }
    };
    let step = state::step_id(&dir, st.open);
    reopen(&dir, &mut st, step.clone());
    let mut reply = json!({
        "ok": true,
        "run": st.run,
        "status": "open",
        "step": step,
        "waitingFor": "agent",
        "next": format!(
            "Tell the agent that run {} is open again. It calls next, then done for the step, whose checks run again in full.",
            st.run
        ),
    });
    if let Some(notice) = notice {
        reply["notice"] = json!(notice);
    }
    persist(&dir, &st, &request, &reply, None)?;
    Ok(reply)
}

fn select(repo: &Repo, run: Option<&str>) -> Result<RunState, Refusal> {
    match run {
        Some(id) if crate::ids::is_ticket_id(id) => state::load(&repo.common_dir, id),
        Some(_) => Err(Refusal::new(
            "bad-request",
            "The run id is not a ticket id.",
            "Use the run id that the stop named, then run adlc-next resume --run ID again.",
        )),
        None => repo
            .branch
            .as_deref()
            .and_then(|branch| state::find_run(&repo.common_dir, branch))
            .ok_or_else(|| {
                Refusal::new(
                    "no-run",
                    "No run on this branch.",
                    "Check out the run's branch, or run `adlc-next resume --run T-…`.",
                )
            }),
    }
}

/// The checks of a resumption. `Ok(Some(notice))` when ADLC cannot tell whether the branch
/// changed after the stop: the stop is older than the record of the branch tip.
pub(crate) fn check(repo: &Repo, st: &RunState) -> Result<Option<String>, Refusal> {
    if st.eval {
        return Err(refuse(
            "resume-eval",
            format!("Run {} is an eval run. An eval run cannot resume.", st.run),
            "Start a new eval run.",
        ));
    }
    match st.status {
        RunStatus::Stopped => {}
        RunStatus::Open => {
            return Err(refuse(
                "run-open",
                format!("Run {} is open; there is nothing to resume.", st.run),
                "Tell the agent to call next to continue the run.",
            ));
        }
        RunStatus::Finished => {
            return Err(refuse(
                "run-finished",
                format!("Run {} is finished; there is nothing to resume.", st.run),
                "Run adlc-next feedback to reopen a certified run for a feedback round.",
            ));
        }
    }
    let Some(branch) = st.branch.as_deref() else {
        return Err(refuse(
            "resume-branch",
            format!("Run {} has no branch, so it cannot resume.", st.run),
            "Call start <request> to begin a new run.",
        ));
    };
    if repo.branch.as_deref() != Some(branch) {
        return Err(refuse(
            "resume-branch",
            format!(
                "The checkout is not on the run's branch {branch}, so run {} cannot resume here.",
                st.run
            ),
            format!("Run `git switch {branch}`, then run adlc-next resume again."),
        ));
    }
    if let Some(other) = state::find_run(&repo.common_dir, branch)
        .filter(|other| other.run != st.run && other.status == RunStatus::Open)
    {
        return Err(refuse(
            "resume-other-run",
            format!(
                "Run {} is open on branch {branch}. One branch holds one open run.",
                other.run
            ),
            format!(
                "Stop run {} first, or continue it instead of run {}.",
                other.run, st.run
            ),
        ));
    }
    let tip = crate::run_record::branch_tip(&repo.top, st);
    match (&st.stopped_head, &tip) {
        (Some(stopped), Some(tip)) if stopped == tip => Ok(None),
        (Some(stopped), tip) => Err(refuse(
            "resume-branch-moved",
            format!(
                "Branch {branch} changed after run {} stopped: its tip was {stopped} at the stop and is {} now. The run's checks did not see the new commits.",
                st.run,
                tip.as_deref().unwrap_or("unreadable")
            ),
            format!(
                "Run `git reset --keep {stopped}` on branch {branch} to drop the commits made after the stop, then run adlc-next resume again. To keep them, start a new run."
            ),
        )),
        (None, _)
            if st.run_record.is_some() && !crate::run_record::folder_on_branch(&repo.top, st) =>
        {
            Err(refuse(
                "resume-folder-removed",
                format!(
                    "Branch {branch} no longer holds the folder `.adlc/changes/{}/` of run {}.",
                    st.folder(),
                    st.run
                ),
                "Restore the folder from the commit before its removal, then run adlc-next resume again. Otherwise start a new run.",
            ))
        }
        (None, _) => Ok(Some(format!(
            "Run {} stopped before ADLC recorded the branch tip at a stop, so ADLC cannot tell whether branch {branch} changed after the stop. The step's checks run again in full.",
            st.run
        ))),
    }
}

pub(crate) fn prompt(repo: &Repo, st: &RunState, step: Option<&str>) -> String {
    let reason = st
        .stopped
        .as_ref()
        .and_then(|stopped| stopped["reason"].as_str())
        .unwrap_or("unknown");
    format!(
        "Run: {}\nBranch: {}\nRequest: {}\nStopped at step: {}\nStop reason: {reason}\n\nResuming opens step {} again, as a retry does. The agent then calls done for it, and the step's checks run again in full. Earlier steps keep their evidence. Commits and the run folder stay as they are. Checkout: {}",
        st.run,
        st.branch.as_deref().unwrap_or("(none)"),
        st.request,
        step.unwrap_or("(unknown)"),
        step.unwrap_or("(unknown)"),
        repo.top.display()
    )
}

/// Opens the stopped run again at its open step, with a fresh try count for that step.
fn reopen(dir: &Path, st: &mut RunState, step: Option<String>) {
    st.resumes.push(Resume {
        stopped: st.stopped.take().unwrap_or(Value::Null),
        stopped_at: st.stopped_at.take(),
        step: step.clone(),
        at: crate::engine::now_millis(),
    });
    st.stopped_step = None;
    st.stopped_head = None;
    st.status = RunStatus::Open;
    st.waiting_for = WaitingFor::Agent;
    st.questions.clear();
    st.counted_refusal = None;
    // The owner's resumption gives the agent new automatic rounds (contract §7.2, "Rules for
    // `done`: the automatic retry").
    st.rounds.clear();
    st.auto_retried.clear();
    // The stop ended the run's planner and builder sessions.
    st.builder = None;
    st.builder_step = None;
    st.planner = None;
    if let Some(step) = &step {
        // The owner's resumption is a retry of the step.
        st.flail.remove(step);
        st.rerun_failures.remove(step);
        st.nudges.remove(step);
        st.setup_refusals.remove(step);
        st.plan_problems.remove(step);
        st.tried.remove(step);
        st.waits.remove(step);
        if st
            .planning_dirty
            .as_ref()
            .is_some_and(|dirty| &dirty.step == step)
        {
            st.planning_dirty = None;
        }
    }
    // The stop kept review findings as not fixed. The resumed run's review rounds check them.
    let _ = std::fs::remove_file(dir.join(adlc_review::stopped::FILE));
}
