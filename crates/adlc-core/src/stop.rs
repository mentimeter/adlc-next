//! Person-only run stopping from the terminal or a confirmed chat prompt.
use crate::{
    engine::persist,
    git::Repo,
    refusal::Refusal,
    state::{self, RunState, RunStatus},
};
use serde_json::{Value, json};

pub struct StopSummary<'a> {
    pub run: &'a str,
    pub branch: &'a str,
    pub request: &'a str,
    pub step: &'a str,
    pub waiting: &'a str,
}

impl StopSummary<'_> {
    fn plain(&self) -> String {
        format!(
            "Run: {}\nBranch: {}\nRequest: {}\nStep: {}\nwaitingFor: {}",
            self.run, self.branch, self.request, self.step, self.waiting
        )
    }
}

pub trait Confirm {
    /// Show the run summary; return true only after the person confirms the stop.
    fn confirm(&mut self, text: &str) -> bool;

    /// Structured summary for clients that present the fields separately.
    fn confirm_run(&mut self, summary: &StopSummary<'_>) -> bool {
        self.confirm(&summary.plain())
    }
}

/// Stop by id from any worktree, or stop this branch's run. Confirmation belongs
/// to the caller, so other person-facing clients can use the same state change.
pub fn stop(repo: &Repo, run: Option<&str>, confirm: &mut dyn Confirm) -> Result<Value, Refusal> {
    stop_with_eval(repo, run, confirm, None)
}

pub(crate) fn stop_with_eval(
    repo: &Repo,
    run: Option<&str>,
    confirm: &mut dyn Confirm,
    eval: Option<&crate::eval::EvalMode>,
) -> Result<Value, Refusal> {
    stop_from(repo, run, confirm, eval, StopSource::Terminal)
}

/// The live dashboard owns a raw-mode screen, so a busy run is refused, not waited on.
pub fn stop_from_dashboard(
    repo: &Repo,
    run: &str,
    confirm: &mut dyn Confirm,
    eval: Option<&crate::eval::EvalMode>,
) -> Result<Value, Refusal> {
    stop_from(repo, Some(run), confirm, eval, StopSource::Dashboard)
}

fn stop_from(
    repo: &Repo,
    run: Option<&str>,
    confirm: &mut dyn Confirm,
    eval: Option<&crate::eval::EvalMode>,
    source: StopSource<'_>,
) -> Result<Value, Refusal> {
    let st = match run {
        Some(id) => {
            if !crate::ids::is_ticket_id(id) {
                return Err(Refusal::new(
                    "bad-request",
                    "The run id is not a ticket id.",
                    "Use the run id returned by start, then run adlc-next stop --run ID again.",
                ));
            }
            state::load(&repo.common_dir, id)?
        }
        None => repo
            .branch
            .as_deref()
            .and_then(|branch| state::find_run(&repo.common_dir, branch))
            .ok_or_else(|| {
                Refusal::new(
                    "no-run",
                    "No run on this branch.",
                    "Check out the run's branch, or run `adlc-next stop --run T-…`.",
                )
            })?,
    };
    crate::eval::check_process(eval, repo, &st)?;
    require_open(&st)?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    // Refuse before the person confirms when a mutant cannot be restored.
    crate::mutant_leftover::check_stop(repo, &st, &dir)?;
    let step = state::step_id(&dir, st.open);
    let waiting = serde_json::to_value(st.waiting_for).expect("serializable waitingFor");
    let branch = if crate::branch_rename::is_run_branch(repo, &st) {
        repo.branch.as_deref()
    } else {
        st.branch.as_deref()
    };
    let summary = StopSummary {
        run: &st.run,
        branch: branch.unwrap_or("(detached)"),
        request: &st.request,
        step: step.as_deref().unwrap_or("(unknown)"),
        waiting: waiting.as_str().unwrap_or_default(),
    };
    if !confirm.confirm_run(&summary) {
        return Err(Refusal::new(
            "stop-cancelled",
            "The run was not stopped.",
            "Run adlc-next stop again and type stop to confirm.",
        )
        .for_owner());
    }
    // Time only the core's work, not the person's confirmation.
    crate::timing::scope(|| stop_confirmed(repo, &dir, &st.run, eval, source))
}

pub(crate) enum StopSource<'a> {
    Terminal,
    Dashboard,
    Chat {
        session: &'a str,
        snapshot: &'a str,
        pending: &'a Value,
        words: Option<&'a str>,
    },
    /// A confirmed remote run action page (contract §7.2, "Remote run actions").
    /// `check` runs under the run lock and refuses a stale page.
    Remote {
        session: &'a str,
        check: &'a mut dyn FnMut(&RunState) -> Result<(), Refusal>,
    },
    /// An owner's signed remote decision, already checked against the run base's keys
    /// (contract §7.2, "Remote decisions").
    Signed {
        decision: &'a str,
    },
    /// The owner's `Stop the run` in the native question prompt, bound by a one-time code
    /// (contract §8, "Plan approval through the prompt"). `check` runs under the run lock,
    /// rechecks the binding and uses the code up.
    Prompt {
        session: &'a str,
        code: &'a str,
        check: &'a mut dyn FnMut(&RunState) -> Result<(), Refusal>,
    },
    /// The owner's word to stop in the chat, relayed with the `adlc_next` tool's
    /// `chat-stop` action and bound to a question that is open in the run (contract §8,
    /// "Stop in the chat under Claude Code"). `check` runs under the run lock and rechecks
    /// the trusted base's opt-in, the session and the open question.
    ChatRelay {
        session: &'a str,
        question: &'a str,
        words: &'a str,
        check: &'a mut dyn FnMut(&RunState) -> Result<(), Refusal>,
    },
}

pub(crate) fn stop_confirmed(
    repo: &Repo,
    dir: &std::path::Path,
    run: &str,
    eval: Option<&crate::eval::EvalMode>,
    source: StopSource<'_>,
) -> Result<Value, Refusal> {
    // Never hold the lock while the person reads. Reload under the engine's
    // lock so a concurrent operation cannot be overwritten by stale state.
    // A confirmed stop ends a running `done` first, with its check commands, whoever started
    // it. The check can run for many minutes (contract §7.1, "Stop a run").
    let mut ended_check = None;
    let first = match state::try_lock(dir) {
        Err(error) if error.code == "run-busy" && crate::done_running::has_active_marker(dir) => {
            match end_running_done(dir)? {
                Some((check, lock)) => {
                    ended_check = Some(check);
                    Ok(lock)
                }
                None => Err(error),
            }
        }
        other => other,
    };
    let _lock = match first {
        Ok(lock) => lock,
        Err(error) if error.code == "run-busy" && matches!(source, StopSource::Dashboard) => {
            return Err(Refusal::new(
                "run-busy",
                "Another adlc-next operation is running on this run, so it was not stopped.",
                "Wait for it to finish, then stop the run again.",
            ));
        }
        Err(error) if error.code == "run-busy" && state::nonblocking_run_locks() => {
            return Err(error);
        }
        Err(error) if error.code == "run-busy" => {
            eprintln!("Waiting for the running operation to finish…");
            state::lock(dir)?
        }
        Err(error) => return Err(error),
    };
    let mut st = state::load(&repo.common_dir, run)?;
    crate::eval::check_process(eval, repo, &st)?;
    require_open(&st)?;
    let decision = match &source {
        StopSource::Signed { decision } => Some(*decision),
        _ => None,
    };
    let code = match &source {
        StopSource::Prompt { code, .. } => Some(*code),
        _ => None,
    };
    let question = match &source {
        StopSource::ChatRelay { question, .. } => Some(*question),
        _ => None,
    };
    let (source, session, confirmation, words) = match source {
        StopSource::Terminal | StopSource::Dashboard => ("terminal", "cli", None, None),
        StopSource::Signed { .. } => ("remote-signed", "remote", None, None),
        StopSource::Prompt { session, check, .. } => {
            check(&st)?;
            ("prompt", session, None, None)
        }
        StopSource::Remote { session, check } => {
            check(&st)?;
            ("remote-page", session, None, None)
        }
        StopSource::ChatRelay {
            session,
            words,
            check,
            ..
        } => {
            check(&st)?;
            ("chat", session, None, Some(words))
        }
        StopSource::Chat {
            session,
            snapshot,
            pending,
            words,
        } => {
            crate::confirm::away_off()?;
            if crate::confirm::state_digest(&st) != snapshot
                || !crate::confirm::allowed_session(repo, pending, session)
            {
                return Err(Refusal::new(
                    "confirmation-stale",
                    "The run or session changed after the confirmation was shown.",
                    "Call confirm again with kind stop.",
                ));
            }
            (
                if words.is_some() {
                    "agent-relayed"
                } else {
                    "chat"
                },
                session,
                Some(pending),
                words,
            )
        }
    };
    crate::branch_rename::sync_for_stop(repo, dir, &mut st)?;
    // A stop during mutation can leave a mutant in a source file. Restore it, or refuse.
    let restored = crate::mutant_leftover::recover_for_stop(repo, &st, dir)?;
    let step = state::step_id(dir, st.open);
    let sessions = st.session_members(&mut |session| state::parent_of(&repo.common_dir, session));
    let children = end_children(dir, &st, session);
    st.status = RunStatus::Stopped;
    st.mark_stopped(step.clone());
    st.stopped = Some(
        json!({"by":"owner","moment":step,"policy":"stop","question":null,"reason":"The owner stopped this run."}),
    );
    st.questions.clear();
    let notice = crate::restart::stop_notice(repo, run);
    let mut reply = json!({"ok":true,"run":st.run,"status":"stopped","step":step,"sessions":sessions,"notice":notice});
    if let Some(file) = restored {
        reply["restoredMutant"] = json!(file);
    }
    if let Some(check) = ended_check {
        reply["endedCheck"] = check;
    }
    // The adapter aborts these sessions where the harness allows it (contract §8,
    // "Capabilities").
    reply["endChildren"] = json!(children);
    let mut request = json!({"op":"stop","session":session,"run":st.run,"source":source});
    if matches!(source, "remote-page" | "remote-signed") {
        request["holder"] = json!(st.session);
    }
    if let Some(decision) = decision {
        request["decision"] = json!(decision);
    }
    if let Some(code) = code {
        request["code"] = json!(code);
        request["holder"] = json!(st.session);
    }
    if let Some(question) = question {
        request["question"] = json!(question);
        request["holder"] = json!(st.session);
    }
    if let Some(words) = words {
        request["words"] = json!(words);
    }
    if let Some(pending) = confirmation {
        crate::confirm::check_generation(repo, pending)?;
    }
    if let Err(error) = persist(dir, &st, &request, &reply, None) {
        // A relayed or remote stop must say that the stop is saved even when its log entry is not.
        if (words.is_some() || matches!(source, "remote-page" | "remote-signed" | "prompt"))
            && state::load(&repo.common_dir, run)
                .is_ok_and(|saved| saved.status == RunStatus::Stopped)
        {
            return Err(Refusal::new(
                "confirmation-log",
                "The run is stopped, but its confirmation could not be saved reliably.",
                "Inspect the run state and log before taking further action.",
            ));
        }
        return Err(error);
    }
    crate::run_record::after_stop(repo, &mut st);
    Ok(reply)
}

/// Ends the `done` that holds the run lock, and returns what it ended with the run lock. `None`
/// when no process of a `done` can be ended from here: the caller then waits or refuses.
fn end_running_done(dir: &std::path::Path) -> Result<Option<(Value, state::RunLock)>, Refusal> {
    let step =
        crate::done_running::marker(dir).map_or(Value::Null, |marker| marker["step"].clone());
    let cancelled = crate::done_cancel::end_for_stop(dir)?;
    let groups = match &cancelled {
        crate::done_cancel::Cancelled::Ended { groups, .. } => groups.clone(),
        crate::done_cancel::Cancelled::Nothing(_) => return Ok(None),
    };
    let lock = cancelled.into_lock().expect("an ended done holds the lock");
    Ok(Some((json!({"step": step, "endedGroups": groups}), lock)))
}

/// The subagent sessions that work for the run and that the stop leaves running: the bound
/// child of a planner or builder dispatch, and a builder or planner that holds the run. Never
/// the root session or the session that stops the run.
fn end_children(dir: &std::path::Path, st: &RunState, stopper: &str) -> Vec<String> {
    let mut children: Vec<String> = Vec::new();
    let candidates = crate::dispatch_state::snapshot(dir)
        .and_then(|record| record.child)
        .into_iter()
        .chain(st.builder.clone())
        .chain(st.planner.clone());
    for session in candidates {
        if st.root_session.as_deref() != Some(session.as_str())
            && session != stopper
            && !children.contains(&session)
        {
            children.push(session);
        }
    }
    children
}

pub(crate) fn require_open(st: &RunState) -> Result<(), Refusal> {
    let (code, message) = match st.status {
        RunStatus::Open => return Ok(()),
        RunStatus::Finished => (
            "run-finished",
            format!("Run {} is finished; there is nothing to stop.", st.run),
        ),
        RunStatus::Stopped => ("run-stopped", format!("Run {} is already stopped.", st.run)),
    };
    Err(Refusal::new(
        code,
        message,
        "Call start <request> to begin a new run.",
    ))
}
