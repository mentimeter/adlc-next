//! Person-only run stopping from the terminal or a confirmed chat prompt.
use crate::{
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

pub fn stop_with_eval(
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
    // Time only ADLC's work, not the person's confirmation.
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
    /// With `leader`, an opted-in leader chat stops the run in the owner's place (contract
    /// §12, "Leader answers"). The stop is recorded as the leader's.
    Remote {
        session: &'a str,
        check: &'a mut dyn FnMut(&RunState) -> Result<(), Refusal>,
        leader: Option<&'a crate::leader_answer::LeaderMark>,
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

/// What a stop source says about the stop, once its checks passed.
struct Admitted<'a> {
    source: &'static str,
    session: &'a str,
    confirmation: Option<&'a Value>,
    words: Option<&'a str>,
}

/// The checks of a stop: the eval process, an open run, and the source's own checks. Only a
/// `Prompt` source's check changes anything: it uses its code up.
fn admit<'a>(
    repo: &Repo,
    st: &RunState,
    eval: Option<&crate::eval::EvalMode>,
    source: &mut StopSource<'a>,
) -> Result<Admitted<'a>, Refusal> {
    crate::eval::check_process(eval, repo, st)?;
    require_open(st)?;
    let admitted = |source, session, confirmation, words| Admitted {
        source,
        session,
        confirmation,
        words,
    };
    Ok(match source {
        StopSource::Terminal | StopSource::Dashboard => admitted("terminal", "cli", None, None),
        StopSource::Signed { .. } => admitted("remote-signed", "remote", None, None),
        StopSource::Prompt { session, check, .. } => {
            check(st)?;
            admitted("prompt", session, None, None)
        }
        StopSource::Remote {
            session,
            check,
            leader,
        } => {
            check(st)?;
            admitted(
                if leader.is_some() {
                    crate::leader_answer::OP
                } else {
                    "remote-page"
                },
                session,
                None,
                None,
            )
        }
        StopSource::ChatRelay {
            session,
            words,
            check,
            ..
        } => {
            check(st)?;
            admitted("chat", session, None, Some(*words))
        }
        StopSource::Chat {
            session,
            snapshot,
            pending,
            words,
        } => {
            crate::confirm::away_off()?;
            // A nested remote stop in a leader chat stays valid across open-run changes
            // (its holder, session ancestry and worktree stay bound in `bound_repo`).
            let snapshot_ok =
                pending["remote"] == true || crate::confirm::state_digest(st) == *snapshot;
            if !snapshot_ok || !crate::confirm::allowed_session(repo, pending, session) {
                return Err(crate::confirm::stale_stop_refusal(pending));
            }
            crate::confirm::check_generation(repo, pending)?;
            admitted(
                if words.is_some() {
                    "agent-relayed"
                } else {
                    "chat"
                },
                session,
                Some(*pending),
                *words,
            )
        }
    })
}

pub(crate) fn stop_confirmed(
    repo: &Repo,
    dir: &std::path::Path,
    run: &str,
    eval: Option<&crate::eval::EvalMode>,
    mut source: StopSource<'_>,
) -> Result<Value, Refusal> {
    // Never hold the lock while the person reads. Reload under the engine's
    // lock so a concurrent operation cannot be overwritten by stale state.
    // A confirmed stop ends a running `done` first, with its check commands, whoever started
    // it. The check can run for many minutes (contract §7.1, "Stop a run"). The stop's checks
    // pass on the saved state first, so a stop that is refused ends nothing.
    let mut ended_check = None;
    let first = match state::try_lock(dir) {
        // A prompt's check uses its code up, so it cannot run before the lock: a prompt stop
        // keeps waiting for the lock.
        Err(error)
            if error.code == "run-busy"
                && crate::done_running::has_active_marker(dir)
                && !matches!(source, StopSource::Prompt { .. }) =>
        {
            let saved = state::load(&repo.common_dir, run)?;
            admit(repo, &saved, eval, &mut source)?;
            match end_running_done(dir)? {
                Some((check, session, lock)) => {
                    ended_check = Some((check, session));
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
    let ended = ended_check.is_some();
    let result = stop_locked(repo, dir, run, eval, source, ended_check);
    if result.is_err() && ended {
        // The check ended, but the run stays open: no owner decision waits for the cancel.
        let _ = crate::done_running::clear_cancelled(dir);
    }
    result
}

fn stop_locked(
    repo: &Repo,
    dir: &std::path::Path,
    run: &str,
    eval: Option<&crate::eval::EvalMode>,
    mut source: StopSource<'_>,
    ended_check: Option<(Value, Option<String>)>,
) -> Result<Value, Refusal> {
    let mut st = state::load(&repo.common_dir, run)?;
    let notify = !st.eval
        && crate::settings::Settings::load()
            .map(|settings| settings.with_run(&st.overrides).notify_waiting)
            .unwrap_or(false);
    let notifications = crate::engine::notifier::Transition::before(&st, notify);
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
    let leader = match &source {
        StopSource::Remote { leader, .. } => leader.cloned(),
        _ => None,
    };
    let Admitted {
        source,
        session,
        confirmation,
        words,
    } = admit(repo, &st, eval, &mut source)?;
    crate::branch_rename::sync_for_stop(repo, dir, &mut st)?;
    // A stop during mutation can leave a mutant in a source file. Restore it, or refuse.
    let restored = crate::mutant_leftover::recover_for_stop(repo, &st, dir)?;
    let step = state::step_id(dir, st.open);
    let planning_stop = step
        .as_deref()
        .is_some_and(|step| matches!(step, "plan" | "questions" | "plan-approval"));
    let sessions = st.session_members(&mut |session| state::parent_of(&repo.common_dir, session));
    let children = end_children(dir, &st, session);
    // The ended `done` was the bound child's: its dispatch record ends with it.
    if let Some((_, Some(child))) = &ended_check {
        let _ = crate::dispatch_state::record_cancel(dir, child);
    }
    st.status = RunStatus::Stopped;
    st.mark_stopped(step.clone());
    // A stop ends the owner's leader-answers opt-in; a resumed run needs a new click
    // (contract §12, "Leader answers").
    crate::leader_answer::clear_locked(repo, run);
    st.stopped = Some(match &leader {
        Some(mark) => {
            st.leader_decisions.push(mark.decision(
                "stop",
                "stop",
                "stop",
                crate::engine::now_millis(),
            ));
            json!({"by":"leader","moment":step,"policy":"stop","question":null,"session":mark.session,"reason":format!("The leader chat stopped this run in the owner's place. The leader's reason, in its own words: {}", mark.reason)})
        }
        None => {
            json!({"by":"owner","moment":step,"policy":"stop","question":null,"reason":"The owner stopped this run."})
        }
    });
    st.questions.clear();
    let notice = crate::restart::stop_notice(repo, run);
    let mut reply = json!({"ok":true,"run":st.run,"status":"stopped","step":step,"sessions":sessions,"notice":notice});
    if let Some(kept) = crate::restart::kept_findings(repo, run) {
        reply["keptFindings"] = kept;
    }
    if let Some(file) = restored {
        reply["restoredMutant"] = json!(file);
    }
    if let Some((check, _)) = ended_check {
        reply["endedCheck"] = check;
    }
    // The adapter aborts these sessions where the harness allows it (contract §8,
    // "Capabilities").
    reply["endChildren"] = json!(children);
    let mut request = json!({"op":"stop","session":session,"run":st.run,"source":source});
    if matches!(
        source,
        "remote-page" | "remote-signed" | crate::leader_answer::OP
    ) {
        request["holder"] = json!(st.session);
    }
    if let Some(mark) = &leader {
        request["reason"] = json!(mark.reason);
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
    if planning_stop && !crate::planning::commit_plan_files(repo, dir, "plan-approval", &st) {
        return Err(Refusal::new(
            "uncommitted-changes",
            "The run is not stopped: ADLC could not commit the plan files.",
            "Make `git commit` work in this checkout, for example by fixing the signing setup, then run stop again.",
        ));
    }
    if let Err(error) = notifications.persist(repo, dir, &mut st, &request, &mut reply, None) {
        // A relayed or remote stop must say that the stop is saved even when its log entry is not.
        if (words.is_some()
            || matches!(
                source,
                "remote-page" | "remote-signed" | "prompt" | crate::leader_answer::OP
            ))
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
#[allow(clippy::type_complexity)]
fn end_running_done(
    dir: &std::path::Path,
) -> Result<Option<(Value, Option<String>, state::RunLock)>, Refusal> {
    let marker = crate::done_running::marker(dir).unwrap_or(Value::Null);
    let step = marker["step"].clone();
    let session = marker["session"].as_str().map(str::to_owned);
    let cancelled = crate::done_cancel::end_for_stop(dir)?;
    let groups = match &cancelled {
        crate::done_cancel::Cancelled::Ended { groups, .. } => groups.clone(),
        crate::done_cancel::Cancelled::Nothing(_) => return Ok(None),
    };
    let lock = cancelled.into_lock().expect("an ended done holds the lock");
    Ok(Some((
        json!({"step": step, "endedGroups": groups}),
        session,
        lock,
    )))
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
        RunStatus::Stopped => {
            return Err(Refusal::new(
                "run-stopped",
                format!("Run {} is already stopped.", st.run),
                crate::resume::stopped_next(st),
            ));
        }
    };
    Err(Refusal::new(
        code,
        message,
        "Call start <request> to begin a new run.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stop sends one notification when the owner turned notifications on, and names the run
    /// folder and the scrubbed request, then `stopped`.
    #[test]
    fn a_stop_notifies_the_owner_when_notifications_are_on() {
        struct Yes;
        impl Confirm for Yes {
            fn confirm(&mut self, _: &str) -> bool {
                true
            }
        }
        let top = crate::testutil::temp_repo("stop-notifies");
        let settings = top.join("personal-settings.json");
        std::fs::write(&settings, r#"{"notify":{"waiting":true}}"#).unwrap();
        let _guard = crate::settings::test_settings(&settings);
        let engine = crate::engine::Engine::new(top.to_path_buf(), crate::steps::stubs())
            .with_settings(Some(settings.clone()));
        let started = engine.handle(&json!({
            "op":"start","session":"owner","request":"Add a note",
            "capabilities":{"notifications":true}
        }));
        assert_eq!(started["ok"], true, "{started}");
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let stopped = stop(&repo, Some(run), &mut Yes).unwrap();
        assert_eq!(stopped["status"], "stopped", "{stopped}");
        let folder = top.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            stopped["notification"],
            json!({"title": format!("adlc-next: {folder}"), "text": "Add a note stopped"})
        );
        let dir = state::run_dir(&repo.common_dir, run);
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        let notified: Vec<Value> = log
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|entry| entry["event"] == "notified")
            .collect();
        assert_eq!(notified.len(), 1, "{notified:?}");
        assert_eq!(notified[0]["moment"], "stopped");
        assert_eq!(notified[0]["sent"], true);
        assert_eq!(
            state::load(&repo.common_dir, run)
                .unwrap()
                .last_notified_moment
                .as_deref(),
            Some("stopped")
        );
    }

    /// The sessions that a stop names to end: the dispatch record's bound child, the builder
    /// and the planner, each once, never the root session or the stopper.
    #[test]
    fn a_stop_names_the_children_that_work_for_the_run() {
        for (row, child, builder, planner, stopper, expected) in [
            (
                "all three",
                Some("child"),
                Some("builder"),
                Some("planner"),
                "root",
                vec!["child", "builder", "planner"],
            ),
            (
                "no record",
                None,
                Some("builder"),
                None,
                "root",
                vec!["builder"],
            ),
            (
                "repeated",
                Some("builder"),
                Some("builder"),
                Some("builder"),
                "root",
                vec!["builder"],
            ),
            (
                "root session",
                Some("root"),
                Some("root"),
                None,
                "cli",
                vec![],
            ),
            (
                "stopper",
                Some("child"),
                Some("builder"),
                None,
                "builder",
                vec!["child"],
            ),
            ("nothing", None, None, None, "root", vec![]),
        ] {
            let dir = crate::testutil::temp_dir("stop-children");
            if let Some(child) = child {
                crate::dispatch_state::record_offer(&dir, "build", 1, "builder", "root").unwrap();
                crate::dispatch_state::record_start(&dir, "root", None, "task").unwrap();
                crate::dispatch_state::record_start(&dir, child, Some("root"), "read").unwrap();
            }
            let mut st = crate::state::tests::sample();
            st.root_session = Some("root".into());
            st.builder = builder.map(str::to_owned);
            st.planner = planner.map(str::to_owned);
            assert_eq!(end_children(&dir, &st, stopper), expected, "{row}");
        }
    }
}
