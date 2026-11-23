//! Adapter requests and capability names (contract 8).
use super::*;

pub const ADAPTER_OPS: [&str; 3] = ["command", "turn-ended", "usage"];
pub const NUDGE_LIMIT: u32 = 3;
pub const CAPABILITIES: [&str; 11] = [
    "toolHook",
    "subagents",
    "modelPerDispatch",
    "turnEnded",
    "questions",
    "notifications",
    "commandExpansion",
    "approvalPrompt",
    "approvalPage",
    "confirmPrompt",
    "usage",
];

/// The command text for `/adlc-next` with no argument when the branch has
/// existing work and no run.
pub const START_EXISTING_WORK: &str = "Call adlc_next with action start and no request, to check the commits on this branch. Then follow each packet and relay questions word for word.";

pub fn command_text(arguments: &str) -> String {
    match arguments.trim() {
        "" => "Call adlc_next with action next to resume the run of this branch. Follow each packet and relay questions word for word.".into(),
        "bug-report" => "Load the adlc-next-report-issue skill and follow it. Do not start a run.".into(),
        _ => format!("Call adlc_next with action start and the following request, word for word. Then follow each packet and relay questions word for word.\n\n{arguments}"),
    }
}

pub fn parse_capabilities(value: Option<&Value>) -> Result<BTreeMap<String, bool>, Refusal> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let invalid = || {
        bad_request(
            "`capabilities` must be an object of known boolean capabilities.",
            format!(
                "Pass booleans for these names only: {}.",
                CAPABILITIES.join(", ")
            ),
        )
    };
    let object = value.as_object().ok_or_else(invalid)?;
    object
        .iter()
        .map(|(name, value)| {
            if !CAPABILITIES.contains(&name.as_str()) {
                return Err(invalid());
            }
            Ok((name.clone(), value.as_bool().ok_or_else(invalid)?))
        })
        .collect()
}

pub fn parse_harness(value: Option<&Value>) -> Result<Option<adlc_models::Harness>, Refusal> {
    value.map(adlc_models::Harness::parse).transpose().map_err(|message| {
        bad_request(&message, "Fix the adapter's harness report. If you set the adapter's modelProvider option, use a provider id without spaces or slashes, or remove it. Then repeat the request.")
    })
}

pub(super) fn harness_base_gateway(harness: &adlc_models::Harness) -> bool {
    harness.model_naming == adlc_models::harness::ModelNaming::ProviderPrefix
        && harness.model_base_url.as_deref().is_some_and(|url| {
            adlc_models::GatewayProvider::from_env().is_ok_and(|provider| provider.serves(url))
        })
}

/// What an owner question adds when the holder's own dispatch record for the
/// step has expired (#569). The core never stops a child, so the text does not
/// say that stopping the run does.
fn expiry_warning(role: &str) -> String {
    format!(
        "\n\nThe {role} for this step made no tool call for 10 minutes, but it may still be running.\n\n- If you reply `retry`, the next packet can offer to dispatch that {role} again.\n- If you reply `stop`, the run ends, but the core does not stop a {role} that is still running."
    )
}

/// The whole spent-nudges question when the holder's own record for the step
/// has expired (#569). Every line is short. `retry` and `stop` mean what they
/// mean in the usual text. The core never stops a child.
fn expired_spent_nudges_text(step: &str, role: &str) -> String {
    format!(
        "The agent ended its turn at step `{step}` after {NUDGE_LIMIT} reminders without calling done.\n\nThe {role} for this step made no tool call for 10 minutes, but it may still be running.\n\nReply with one choice:\n\n- `retry`: give the agent {NUDGE_LIMIT} more reminders. The next packet can offer to dispatch that {role} again.\n- `stop`: end the run. The core does not stop a {role} that is still running."
    )
}

struct WakePlan {
    turn_id: String,
    generation: u64,
}

struct WakeCommit {
    plan: Option<WakePlan>,
    identity: Option<(String, Option<u64>)>,
    request: Value,
    staged: bool,
    persisted: bool,
}

fn prepare_turn_wake(st: &mut RunState, session: &str, plan: Option<&WakePlan>, reply: &mut Value) {
    st.turn_wakes.remove(session);
    if let Some(plan) = plan
        && let Some(ms) = reply.get("wakeAfterMs").and_then(Value::as_u64)
    {
        st.turn_wakes.insert(
            session.to_owned(),
            state::TurnWake {
                turn_id: plan.turn_id.clone(),
                generation: plan.generation,
                deadline: now_millis().saturating_add(ms),
                delay: ms,
            },
        );
        reply["wakeId"] = json!(plan.turn_id);
        reply["wakeGeneration"] = json!(plan.generation);
    }
}

fn stage_turn_reply(st: &mut RunState, session: &str, commit: &mut WakeCommit, reply: &mut Value) {
    prepare_turn_wake(st, session, commit.plan.as_ref(), reply);
    if st.status == RunStatus::Open
        && let Some((id, generation)) = &commit.identity
        && reply.get("nudge").and_then(Value::as_str).is_some()
    {
        st.pending_turns
            .entry(session.to_owned())
            .or_default()
            .push(state::PendingTurn {
                turn_id: id.clone(),
                generation: *generation,
                epoch: st.turn_epoch,
                open: st.open,
                waiting_for: st.waiting_for,
                nudges: st.nudges.clone(),
                flail: st.flail.clone(),
                questions: st.questions.clone(),
                request: commit.request.clone(),
                reply: reply.clone(),
                notification: None,
            });
        commit.staged = true;
    }
}

fn remove_pending_turn(st: &mut RunState, session: &str, id: &str, generation: Option<u64>) {
    if let Some(pending) = st.pending_turns.get_mut(session) {
        pending.retain(|turn| turn.turn_id != id || turn.generation != generation);
        if pending.is_empty() {
            st.pending_turns.remove(session);
        }
    }
}

fn finish_turn_reply(
    dir: &Path,
    st: &mut RunState,
    session: &str,
    commit: &mut WakeCommit,
) -> Result<(), Refusal> {
    if commit.staged
        && let Some((id, generation)) = &commit.identity
    {
        remove_pending_turn(st, session, id, *generation);
        state::save_atomic(dir, st).map_err(|error| state_io(dir, &error))?;
    }
    commit.persisted = true;
    Ok(())
}

fn recover_pending_turn(
    dir: &Path,
    st: &mut RunState,
    session: &str,
    id: &str,
    generation: Option<u64>,
    request: &Value,
) -> Result<Option<Value>, Refusal> {
    let Some(pending) = st
        .pending_turns
        .get(session)
        .and_then(|turns| {
            turns
                .iter()
                .find(|turn| turn.turn_id == id && turn.generation == generation)
        })
        .cloned()
    else {
        return Ok(None);
    };
    let stale = pending.epoch != st.turn_epoch
        || pending.open != st.open
        || pending.waiting_for != st.waiting_for
        || pending.nudges != st.nudges
        || pending.flail != st.flail
        || pending.questions != st.questions;
    let log = dir.join("log.jsonl");
    let invalid_log = || {
        Refusal::new(
            "state-unreadable",
            "The run log has an incomplete or invalid entry.",
            "Ask the owner to restore the run log from backup, then repeat the request.",
        )
    };
    let (logged, recorded, suppressed) = match std::fs::read(&log) {
        Ok(bytes) => {
            if !bytes.is_empty() && !bytes.ends_with(b"\n") {
                return Err(invalid_log());
            }
            let (mut logged, mut recorded, mut suppressed) = (false, false, false);
            for line in bytes
                .split(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty())
            {
                let entry: Value = serde_json::from_slice(line).map_err(|_| invalid_log())?;
                if entry.get("request") == Some(&pending.request) {
                    recorded = true;
                    match entry["event"].as_str() {
                        Some("turn-nudge-suppressed") => suppressed = true,
                        Some("turn-nudge-saved" | "turn-nudge-recovered") => {}
                        _ => logged = true,
                    }
                }
            }
            (logged, recorded, suppressed)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (false, false, false),
        Err(error) => return Err(state_io(dir, &error)),
    };
    let mut reply = pending.reply;
    current_turn_wake(st, session, &mut reply);
    if recorded {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&log)
            .and_then(|file| file.sync_all())
            .map_err(|error| state_io(dir, &error))?;
    }
    if stale && !suppressed {
        state::append_log(
            dir,
            &json!({"ts":now_millis(),"event":"turn-nudge-suppressed",
            "request":pending.request}),
        )
        .map_err(|error| state_io(dir, &error))?;
    } else if !stale {
        if !recorded {
            state::append_log(
                dir,
                &json!({"ts":now_millis(),"event":"turn-nudge-saved",
                "request":pending.request}),
            )
            .map_err(|error| state_io(dir, &error))?;
        }
        state::append_log(
            dir,
            &json!({"ts":now_millis(),"event":"turn-nudge-recovered",
            "request":request,"reply":reply}),
        )
        .map_err(|error| state_io(dir, &error))?;
    }
    remove_pending_turn(st, session, id, generation);
    state::save_atomic(dir, st).map_err(|error| state_io(dir, &error))?;
    if !stale
        && !logged
        && let Some(notification) = &pending.notification
    {
        notifier::deliver_pending(dir, notification);
    }
    Ok((!stale).then_some(reply))
}

fn current_turn_wake(st: &RunState, session: &str, reply: &mut Value) {
    if let Some(wake) = st.turn_wakes.get(session) {
        reply["wakeAfterMs"] = json!(wake.deadline.saturating_sub(now_millis()).min(wake.delay));
        reply["wakeId"] = json!(wake.turn_id);
        reply["wakeGeneration"] = json!(wake.generation);
    } else if let Some(reply) = reply.as_object_mut() {
        reply.remove("wakeAfterMs");
        reply.remove("wakeId");
        reply.remove("wakeGeneration");
    }
}

fn duplicate_turn_reply(st: &RunState, session: &str) -> Value {
    let mut reply = json!({"ok":true,"nudge":null,"duplicate":true});
    current_turn_wake(st, session, &mut reply);
    reply
}

impl Engine {
    pub(super) fn adapter_handle(
        &self,
        op: &str,
        obj: &Map<String, Value>,
        session: &str,
    ) -> Option<Result<Value, Refusal>> {
        match op {
            "command" => Some(match obj.get("arguments") {
                None => Ok(json!({"ok":true,"text":self.resume_text()})),
                Some(Value::String(args)) if args.trim().is_empty() => {
                    Ok(json!({"ok":true,"text":self.resume_text()}))
                }
                Some(Value::String(args))
                    if matches!(args.trim(), "settings" | "/adlc-next settings") =>
                {
                    Ok(
                        json!({"ok":true,"text":"Personal settings live in the adlc-next-user-config skill."}),
                    )
                }
                Some(Value::String(args)) => {
                    let mut reply = json!({"ok":true,"text":command_text(args)});
                    if !matches!(args.trim(), "" | "bug-report") {
                        reply["request"] = json!(args);
                    }
                    Ok(reply)
                }
                _ => Err(bad_request(
                    "`arguments` must be text.",
                    "Pass the command's arguments as a string, or leave them out to resume.",
                )),
            }),
            "turn-ended" => Some(match self.turn_ended(session, obj) {
                Err(refusal)
                    if refusal.code == "state-io"
                        && obj.get("wake").and_then(Value::as_bool) == Some(true)
                        && obj
                            .get("turnId")
                            .and_then(Value::as_str)
                            .is_some_and(|id| !id.trim().is_empty())
                        && obj.get("wakeGeneration").and_then(Value::as_u64).is_some() =>
                {
                    let mut reply = refusal.to_json();
                    reply["wakeAfterMs"] = json!(5_000);
                    reply["wakeId"] = obj["turnId"].clone();
                    reply["wakeGeneration"] = obj["wakeGeneration"].clone();
                    Ok(reply)
                }
                result => result,
            }),
            "usage" => Some(self.usage(session, obj)),
            _ => None,
        }
    }

    /// `/adlc-next` with no argument starts a run for existing work when the
    /// branch has no run and qualifies. Otherwise it resumes.
    fn resume_text(&self) -> String {
        let existing = git::discover(&self.cwd).is_ok_and(|repo| {
            repo.branch
                .as_ref()
                .is_some_and(|branch| state::find_run(&repo.common_dir, branch).is_none())
                && crate::existing_work::local::gather(&repo).is_ok()
        });
        if existing {
            START_EXISTING_WORK.into()
        } else {
            command_text("")
        }
    }

    fn usage(&self, session: &str, obj: &Map<String, Value>) -> Result<Value, Refusal> {
        let repo = git::discover(&self.cwd)?;
        let parent = match obj.get("parentSession") {
            Some(Value::Null) => None,
            Some(Value::String(parent)) if !parent.trim().is_empty() && parent != session => {
                Some(parent.as_str())
            }
            _ => {
                return Err(bad_request(
                    "Invalid `parentSession`.",
                    "Pass the parent session id or null, then retry.",
                ));
            }
        };
        let known = state::parent_of(&repo.common_dir, session);
        if parent.zip(known.as_deref()).is_some_and(|(a, b)| a != b) {
            return Err(bad_request(
                "The session parent does not match the recorded parent.",
                "Use the recorded parent and retry.",
            ));
        }
        let mut chain = vec![session.to_owned()];
        let mut current = parent.or(known.as_deref()).map(str::to_owned);
        while let Some(id) = current {
            if chain.len() > 32 || chain.contains(&id) {
                return Err(bad_request(
                    "The session parent chain is invalid.",
                    "Fix the session ancestry and retry.",
                ));
            }
            current = state::parent_of(&repo.common_dir, &id);
            chain.push(id);
        }
        let mut runs = Vec::new();
        if let Ok(entries) = std::fs::read_dir(state::runs_dir(&repo.common_dir)) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if crate::ids::is_ticket_id(&name)
                    && let Ok(st) = state::load(&repo.common_dir, &name)
                    && st.run == name
                    && let Some(distance) = chain
                        .iter()
                        .position(|id| id == &st.session || st.sessions.contains(id))
                {
                    runs.push((distance, st));
                }
            }
        }
        runs.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| y.run.cmp(&x.run)));
        let Some((_, st)) = runs.into_iter().next() else {
            return Err(Refusal::new(
                "usage-run-not-found",
                "The reporting session does not belong to a run.",
                "Report usage from a run session or its child, then retry.",
            ));
        };
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let _lock = state::lock(&dir)?;
        if let Some(parent) = parent {
            state::record_parent(&repo.common_dir, session, parent)
                .map_err(|e| state_io(&state::sessions_dir(&repo.common_dir), &e))?;
        }
        let reply = crate::run_usage::record(&dir, &Value::Object(obj.clone()))?;
        // #613: a background dispatch reports its child at once. Bind it so the
        // holder's turn end, which can come before the child's first tool call,
        // does not drop the in-flight record.
        if let Some(parent) = parent
            && obj.get("dispatch").is_some_and(Value::is_object)
        {
            let _ = crate::dispatch_state::record_start(&dir, session, Some(parent), "");
        }
        Ok(reply)
    }

    fn turn_ended(&self, session: &str, obj: &Map<String, Value>) -> Result<Value, Refusal> {
        let silent = json!({"ok":true,"nudge":null});
        let repo = match git::discover(&self.cwd) {
            Ok(repo) => repo,
            Err(_) => return Ok(silent),
        };
        let record_dispatch_turn_end = || {
            if obj.get("wake").and_then(Value::as_bool) != Some(true) {
                // A child can return without adopting the run.
                if let Ok(entries) = std::fs::read_dir(state::runs_dir(&repo.common_dir)) {
                    for entry in entries.flatten() {
                        let turn_id = obj
                            .get("turnId")
                            .and_then(Value::as_str)
                            .filter(|id| !id.trim().is_empty());
                        let _ = if turn_id.is_some() {
                            crate::dispatch_state::record_turn_end_with_id(
                                &entry.path(),
                                session,
                                turn_id,
                            )
                        } else {
                            crate::dispatch_state::record_turn_end(&entry.path(), session)
                        };
                    }
                }
            }
        };
        let titled = |st: &RunState, mut reply, settings: Option<&Result<Settings, Refusal>>| {
            self.add_session_title(&mut reply, st, &repo, session, settings);
            reply
        };
        let Some(st) = state::find_open_run_of(&repo.common_dir, session) else {
            record_dispatch_turn_end();
            if let Some(st) = repo
                .branch
                .as_deref()
                .and_then(|branch| state::find_run(&repo.common_dir, branch))
                .filter(|st| {
                    st.status != RunStatus::Open && st.root_session.as_deref() == Some(session)
                })
                && crate::eval::check_run(self.eval.as_ref(), &repo, &st).is_ok()
            {
                return Ok(titled(&st, silent, None));
            }
            return Ok(silent);
        };
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let _lock = match state::lock(&dir) {
            Ok(lock) => lock,
            Err(_) if !dir.exists() => return Ok(silent),
            Err(error) => return Err(error),
        };
        let Ok(mut st) = state::load(&repo.common_dir, &st.run) else {
            record_dispatch_turn_end();
            return Ok(silent);
        };
        if st.session != session {
            record_dispatch_turn_end();
            return Ok(
                if st.root_session.as_deref() == Some(session)
                    && crate::eval::check_run(self.eval.as_ref(), &repo, &st).is_ok()
                {
                    titled(&st, silent, None)
                } else {
                    silent
                },
            );
        }
        crate::eval::check_run(self.eval.as_ref(), &repo, &st)?;
        let scheduled = obj.get("wake").and_then(Value::as_bool) == Some(true);
        let turn_id = match obj.get("turnId") {
            None => None,
            Some(Value::String(id)) if !id.trim().is_empty() => Some(id),
            _ => {
                return Err(bad_request(
                    "`turnId` must be non-empty text.",
                    "Pass the completion event identity as text, or omit it for a legacy adapter.",
                ));
            }
        };
        let generation = match obj.get("wakeGeneration") {
            None => None,
            Some(value) if scheduled && turn_id.is_some() && value.as_u64().is_some() => {
                value.as_u64()
            }
            _ => {
                return Err(bad_request(
                    "Invalid wake identity.",
                    "Pass `wakeGeneration` with `wake: true` and its `turnId`, or omit both.",
                ));
            }
        };
        let tracked_wake = scheduled && turn_id.is_some() && generation.is_some();
        let mut request = Value::Object(obj.clone());
        if let Some(harness) = request.get_mut("harness").and_then(Value::as_object_mut) {
            harness.remove("modelBaseURL");
        }
        if (!scheduled || tracked_wake)
            && let Some(id) = turn_id
            && let Some(reply) =
                recover_pending_turn(&dir, &mut st, session, id, generation, &request)?
        {
            return Ok(reply);
        }
        if tracked_wake
            && !st.turn_wakes.get(session).is_some_and(|wake| {
                Some(&wake.turn_id) == turn_id && Some(wake.generation) == generation
            })
        {
            return Ok(duplicate_turn_reply(&st, session));
        }
        if !scheduled
            && let Some(id) = turn_id
            && !st
                .ended_turns
                .entry(session.to_owned())
                .or_default()
                .insert(id.clone())
        {
            return Ok(duplicate_turn_reply(&st, session));
        }
        if turn_id.is_some() || !st.pending_turns.is_empty() {
            st.turn_epoch = st.turn_epoch.saturating_add(1);
        }
        let prior_wake = st.turn_wakes.get(session).cloned();
        let plan = if tracked_wake {
            turn_id.map(|id| WakePlan {
                turn_id: id.clone(),
                generation: generation.unwrap_or_default().saturating_add(1),
            })
        } else if scheduled {
            // An old adapter may still have a timer for this shared wake.
            prior_wake.as_ref().map(|wake| WakePlan {
                turn_id: wake.turn_id.clone(),
                generation: wake.generation.saturating_add(1),
            })
        } else {
            turn_id.map(|id| WakePlan {
                turn_id: id.clone(),
                generation: 0,
            })
        };
        if !scheduled && let Some(plan) = &plan {
            st.turn_wakes.remove(session);
            // Away answers save each answer before the final reply. Keep a
            // recoverable wake in those intermediate states.
            if let Some(ms) = self.away_wake(&st, &repo).ok().flatten() {
                st.turn_wakes.insert(
                    session.to_owned(),
                    state::TurnWake {
                        turn_id: plan.turn_id.clone(),
                        generation: plan.generation,
                        deadline: now_millis().saturating_add(ms),
                        delay: ms,
                    },
                );
            }
        }
        record_dispatch_turn_end();
        let identity = if !scheduled || tracked_wake {
            turn_id.map(|id| (id.clone(), generation))
        } else {
            None
        };
        let mut commit = WakeCommit {
            plan,
            identity,
            request,
            staged: false,
            persisted: false,
        };
        let mut result = self.turn_ended_for_run(&repo, &dir, &mut st, session, obj, &mut commit);
        if let Ok(reply) = &mut result
            && !commit.persisted
            && (commit.plan.is_some() || prior_wake.is_some())
        {
            prepare_turn_wake(&mut st, session, commit.plan.as_ref(), reply);
            state::save_atomic(&dir, &st).map_err(|error| state_io(&dir, &error))?;
        }
        result
    }

    fn turn_ended_for_run(
        &self,
        repo: &Repo,
        dir: &Path,
        st: &mut RunState,
        session: &str,
        obj: &Map<String, Value>,
        commit: &mut WakeCommit,
    ) -> Result<Value, Refusal> {
        let silent = json!({"ok":true,"nudge":null});
        let titled = |st: &RunState, mut reply, settings: Option<&Result<Settings, Refusal>>| {
            self.add_session_title(&mut reply, st, repo, session, settings);
            reply
        };
        if let Some(reply) = self.eval_turn_reply(repo, st) {
            let mut reply = titled(st, reply, None);
            stage_turn_reply(st, session, commit, &mut reply);
            persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
            finish_turn_reply(dir, st, session, commit)?;
            return Ok(reply);
        }
        if st.status != RunStatus::Open {
            return Ok(titled(st, silent, None));
        }
        let settings = Self::open_personal_settings(st);
        let titled_open = |st: &RunState, reply| titled(st, reply, settings.as_ref());
        let personal = settings.as_ref().and_then(|value| value.as_ref().ok());
        let notifications = notifier::Transition::before(
            dir,
            st,
            personal.is_some_and(|settings| settings.notify_waiting),
        );
        let scheduled = obj.get("wake").and_then(Value::as_bool) == Some(true);
        let mut taken = Vec::new();
        let away = (|| {
            let Some(_) = self.away_wake(st, repo)? else {
                return Ok(None);
            };
            self.table.check_binding(dir)?;
            crate::signals::check_existing_work(&repo.top, dir, st)?;
            taken = match self.take_away_answers(st, repo, None) {
                Ok(answers) => answers,
                Err(error) => {
                    taken = error.taken;
                    return Err(error.refusal);
                }
            };
            self.away_wake(st, repo)
        })();
        let wake = match away {
            Ok(wake) => wake,
            Err(error) => {
                if scheduled {
                    return Ok(titled_open(st, silent));
                }
                let Some(step) = self.open_step(st, repo) else {
                    return Ok(titled_open(st, silent));
                };
                let count = st.nudges.entry(step.id.to_string()).or_default();
                if *count >= NUDGE_LIMIT {
                    return Ok(titled_open(st, silent));
                }
                *count += 1;
                let saved = if taken.is_empty() {
                    String::new()
                } else {
                    format!(
                        "Answered while you were away: {}. ",
                        taken
                            .iter()
                            .map(|a| format!("{}: {}", a.question, a.text))
                            .collect::<Vec<_>>()
                            .join("; ")
                    )
                };
                let mut reply = titled_open(
                    st,
                    json!({"ok":true,"nudge":format!(
                        "{saved}Away answers could not be taken: {} {} Call adlc_next with action next.", error.message, error.next
                    )}),
                );
                stage_turn_reply(st, session, commit, &mut reply);
                notifications.persist(
                    repo,
                    dir,
                    st,
                    &Value::Object(obj.clone()),
                    &mut reply,
                    None,
                )?;
                finish_turn_reply(dir, st, session, commit)?;
                return Ok(reply);
            }
        };
        if !taken.is_empty() || wake.is_some() {
            let mut reply = json!({"ok":true,"nudge":if taken.is_empty() { Value::Null } else {
                json!(format!("Answered while you were away: {}. Call adlc_next with action next.",
                    taken.iter().map(|a| format!("{}: {}", a.question, a.text)).collect::<Vec<_>>().join("; ")))
            }});
            if let Some(wake) = wake {
                reply["wakeAfterMs"] = json!(wake);
            }
            let mut reply = titled_open(st, reply);
            stage_turn_reply(st, session, commit, &mut reply);
            notifications.persist(repo, dir, st, &Value::Object(obj.clone()), &mut reply, None)?;
            finish_turn_reply(dir, st, session, commit)?;
            return Ok(reply);
        }
        // #613, #569: classify the dispatch record once, from one snapshot and
        // one clock reading, so a record is never both running and expired. A
        // scheduled wake after the holder's record expired takes the normal
        // unscheduled path, so the holder hears about the step again.
        let now = now_millis();
        let record = crate::dispatch_state::snapshot(dir);
        let phase = record
            .as_ref()
            .and_then(|record| record.phase(st.open, now));
        let held = record.as_ref().filter(|record| record.held_by(session));
        let expired_child =
            scheduled && held.is_some() && phase == Some(crate::dispatch_state::Phase::Expired);
        if scheduled && !expired_child {
            let mut reply = silent;
            // #569: a child's tool call can refresh the expiry after the wake
            // was set. The early wake spends nothing and sends no nudge. It only
            // sets the timer again for the refreshed expiry, so the run does not
            // stall. It never dispatches, and it needs a run that waits for the
            // agent.
            if st.waiting_for == WaitingFor::Agent
                && phase == Some(crate::dispatch_state::Phase::Live)
                && let Some(flight) = held
                && self
                    .open_step(st, repo)
                    .is_some_and(|step| step.id == flight.step)
                && let Some(wake) = flight.wake_after_ms(now)
            {
                reply["wakeAfterMs"] = json!(wake);
            }
            return Ok(titled_open(st, reply));
        }
        if st.waiting_for != WaitingFor::Agent {
            return Ok(titled_open(st, silent));
        }
        let Some(step) = self.open_step(st, repo) else {
            return Ok(titled_open(st, silent));
        };
        // #613: harnesses run subagents in the background, so the holder's turn
        // ends while its planner or builder still works. That turn is no try and
        // needs no nudge; the child's return wakes the holder.
        let running = phase == Some(crate::dispatch_state::Phase::Live);
        // #569: the session's own record for this step, expired in the same
        // snapshot. Expiry does not prove that the child stopped.
        let expired_flight = held.filter(|flight| {
            phase == Some(crate::dispatch_state::Phase::Expired) && flight.step == step.id
        });
        if let Some(flight) = record
            .as_ref()
            .filter(|flight| running && flight.dispatched_by(session) && flight.step == step.id)
        {
            // A child that fails or is aborted reports no turn end. Wake the
            // holder when the record expires, so the run does not stall.
            let mut reply = silent;
            if let Some(wake) = flight.wake_after_ms(now) {
                reply["wakeAfterMs"] = json!(wake);
            }
            return Ok(titled_open(st, reply));
        }
        let mut fingerprint_changed = false;
        if st.builder.as_deref() != Some(session)
            && let Some(failure) = st
                .counted_refusal
                .as_mut()
                .filter(|failure| failure.step == step.id)
        {
            let current = adlc_packs::changes::checkout_fingerprint(&repo.top);
            if current != failure.fingerprint {
                failure.fingerprint = current;
                fingerprint_changed = true;
            } else if current.is_some() {
                let failure = st.counted_refusal.take().expect("matched refusal");
                if let Some((id, _)) = Self::count_refusal(st, failure, || None) {
                    if let Some(flight) = expired_flight
                        && let Some(question) = st.questions.iter_mut().find(|q| q.id == id)
                    {
                        question.text.push_str(&expiry_warning(&flight.role));
                    }
                    let reply = self.eval_turn_reply(repo, st).unwrap_or_else(|| {
                        json!({"ok":true,"nudge":format!("Call adlc_next with action next to see the owner question `{id}`.")})
                    });
                    let mut reply = titled_open(st, reply);
                    stage_turn_reply(st, session, commit, &mut reply);
                    notifications.persist(
                        repo,
                        dir,
                        st,
                        &Value::Object(obj.clone()),
                        &mut reply,
                        None,
                    )?;
                    finish_turn_reply(dir, st, session, commit)?;
                    return Ok(reply);
                }
            }
        }
        let count = st.nudges.entry(step.id.to_string()).or_default();
        if *count >= NUDGE_LIMIT {
            if st.builder.as_deref() != Some(session)
                && self.eval.is_none()
                && !st.eval
                && st.questions.is_empty()
                && !crate::confirm::pending(repo, session)
                && !running
                && !crate::second_opinion_step::review_like(step.id)
                && !fingerprint_changed
            {
                let text = match expired_flight {
                    Some(flight) => expired_spent_nudges_text(step.id, &flight.role),
                    None => format!(
                        "The agent ended its turn at step `{}` after {NUDGE_LIMIT} reminders without calling done.\n\nReply retry to give the agent {NUDGE_LIMIT} more reminders, or stop to end the run.",
                        step.id
                    ),
                };
                let (id, _) = Self::open_handover(st, step.id, text);
                let mut reply = titled_open(
                    st,
                    json!({"ok":true,"nudge":format!("Call adlc_next with action next to see the owner question `{id}`.")}),
                );
                stage_turn_reply(st, session, commit, &mut reply);
                notifications.persist(
                    repo,
                    dir,
                    st,
                    &Value::Object(obj.clone()),
                    &mut reply,
                    None,
                )?;
                finish_turn_reply(dir, st, session, commit)?;
                return Ok(reply);
            }
            let mut silent = titled_open(st, silent);
            if fingerprint_changed {
                stage_turn_reply(st, session, commit, &mut silent);
                persist(dir, st, &Value::Object(obj.clone()), &silent, None)?;
                finish_turn_reply(dir, st, session, commit)?;
            }
            return Ok(silent);
        }
        *count += 1;
        let mut instruction = step.instruction_for(&st.run);
        if step.id == "pull-request" && !st.eval {
            instruction = crate::pull_request_step::instruction(
                dir,
                instruction,
                personal.is_some_and(|s| s.pull_request_draft),
            );
        }
        // #569: an expired record does not prove the child stopped.
        let expired_warning = expired_flight
            .map(|flight| {
                format!(
                    " The {} for this step made no tool call for 10 minutes. It may still be running. Do not dispatch another one unless you know it has stopped.",
                    flight.role
                )
            })
            .unwrap_or_default();
        let mut nudge = format!(
            "The open step is `{}`.{expired_warning} {instruction} Call adlc_next with action done when its work is ready, or next to see the packet again.",
            step.id
        );
        if matches!(step.id, "minimal" | "pull-request")
            && let Some(settings) = personal
        {
            crate::steps::add_title_rule(&mut nudge, &settings.pull_request_title_rule);
        }
        let mut reply = titled_open(st, json!({"ok":true,"nudge":nudge}));
        stage_turn_reply(st, session, commit, &mut reply);
        persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
        finish_turn_reply(dir, st, session, commit)?;
        Ok(reply)
    }

    fn eval_turn_reply(&self, repo: &Repo, st: &mut RunState) -> Option<Value> {
        let mode = self.eval.as_ref()?;
        if !self.settle_eval(repo, st, mode, None) {
            return None;
        }
        let mut reply = json!({"ok":true,"nudge":format!("{} Call next to see the result.", crate::eval::notice(st)),"notice":crate::eval::notice(st)});
        crate::eval::update_reply(&mut reply, st);
        if !st.questions.is_empty() {
            reply["nudge"] =
                json!("Eval owner-model answers are pending. Call done to settle them.");
        }
        Some(reply)
    }
}
