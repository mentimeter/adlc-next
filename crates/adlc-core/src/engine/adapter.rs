//! Adapter requests and capability names (contract 8).
use super::*;

pub const ADAPTER_OPS: [&str; 4] = ["command", "turn-ended", "usage", "session-reverted"];
pub const NUDGE_LIMIT: u32 = 3;
/// Silent turn ends at a review-like step after its nudges are spent, before
/// the owner handover opens. A verifier is not tracked, so this bounds the
/// wait by turns without progress instead.
pub const REVIEW_TURN_LIMIT: u32 = 10;
pub const CAPABILITIES: [&str; 13] = [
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
    "judgeDispatch",
    "nativeQuestion",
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

const MESSAGE_LIST_LIMIT: usize = 512;
const MESSAGE_ID_LIMIT: usize = 512;

/// An oversized optional list is unknown, not evidence of a missing message.
pub(super) fn message_ids(value: &Value, field: &str) -> Result<Option<Vec<String>>, Refusal> {
    let invalid = || {
        bad_request(
            &format!("`{field}` must be an ordered list of distinct non-empty message ids."),
            "Pass message ids in their reported order, or omit the list.",
        )
    };
    let ids = value.as_array().ok_or_else(invalid)?;
    if ids.len() > MESSAGE_LIST_LIMIT {
        return Ok(None);
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut result = Vec::with_capacity(ids.len());
    for value in ids {
        let id = value
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(invalid)?;
        if id.len() > MESSAGE_ID_LIMIT {
            return Ok(None);
        }
        if !seen.insert(id) {
            return Err(invalid());
        }
        result.push(id.to_owned());
    }
    Ok(Some(result))
}

pub(super) fn compaction(value: &Value, field: &str) -> Result<Value, Refusal> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(id) if !id.trim().is_empty() => Ok(value.clone()),
        _ => Err(bad_request(
            &format!("`{field}` must be a non-empty compaction id or null."),
            "Pass the reported compaction id or null.",
        )),
    }
}

fn tracks_undo(repo: &Repo, session: &str) -> Option<bool> {
    let entries = match std::fs::read_dir(state::runs_dir(&repo.common_dir)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    for entry in entries {
        let entry = entry.ok()?;
        let id = entry.file_name().to_string_lossy().into_owned();
        if !crate::ids::is_ticket_id(&id) {
            continue;
        }
        let st = state::load(&repo.common_dir, &id).ok()?;
        if st.run != id {
            return None;
        }
        if st.status == RunStatus::Open
            && st.start_session.as_deref() == Some(session)
            && st.start_message.is_some()
        {
            return Some(true);
        }
    }
    Some(false)
}

fn release_title_safe(repo: &Repo, st: &RunState, session: &str) -> bool {
    st.root_session.as_deref() == Some(session)
        && std::fs::read_dir(state::runs_dir(&repo.common_dir)).is_ok_and(|entries| {
            entries.into_iter().all(|entry| {
                let Ok(entry) = entry else {
                    return false;
                };
                let id = entry.file_name().to_string_lossy().into_owned();
                if !crate::ids::is_ticket_id(&id) || id == st.run {
                    return true;
                }
                state::load(&repo.common_dir, &id).is_ok_and(|other| {
                    if other.run != id {
                        return false;
                    }
                    let related = other.root_session.as_deref() == Some(session)
                        || other.includes_session(&repo.common_dir, session);
                    !related || (other.status != RunStatus::Open && other.run < st.run)
                })
            })
        })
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

/// The whole spent-nudges question when the holder's own record for the step
/// has expired (#569). Every line is short. `retry` and `stop` mean what they
/// mean in the usual text. The core never stops a child.
fn expired_spent_nudges_text(step: &str, role: &str) -> String {
    format!(
        "The agent ended its turn at step `{step}` after {NUDGE_LIMIT} reminders without calling done.\n\nThe {role} for this step made no tool call for 10 minutes, but it may still be running.\n\nReply with one choice:\n\n- `retry`: give the agent {NUDGE_LIMIT} more reminders. The next packet can offer to dispatch that {role} again.\n- `stop`: end the run. The core does not stop a {role} that is still running."
    )
}

/// The spent-nudges question at a review-like step, after
/// `REVIEW_TURN_LIMIT` more silent turn ends without progress.
fn review_turns_text(step: &str) -> String {
    let turns = NUDGE_LIMIT + REVIEW_TURN_LIMIT + 1;
    format!(
        "The agent ended {turns} turns at step `{step}` without progress. A verifier may still be running.\n\nReply retry to give the agent {NUDGE_LIMIT} more reminders, or stop to end the run."
    )
}

/// The spent-nudges question when the agent's last `done` at the step was refused. The
/// agent did call done, so the owner sees that refusal and its fix.
fn refused_spent_nudges_text(step: &str, message: &str, next: &str) -> String {
    handover::owner_text(
        &format!(
            "The agent called done at step `{step}` and the core refused it. Then the agent ended its turn {NUDGE_LIMIT} times without another try."
        ),
        message,
        next,
        &format!("give the agent {NUDGE_LIMIT} more reminders."),
    )
}

/// The spent-nudges question when away answers could not be taken.
fn away_failure_text(step: &str, message: &str, next: &str) -> String {
    handover::owner_text(
        &format!("Away answers could not be taken at step `{step}` after {NUDGE_LIMIT} reminders."),
        message,
        next,
        &format!("give the agent {NUDGE_LIMIT} more reminders."),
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

/// The end-of-turn rule for another hook, such as a cloud environment's Stop hook, that asks
/// the agent to commit or push. The run's order wins (contract §7.2, "Rules for `done`: nudges").
pub const HOOK_ORDER: &str = "Another hook that asks you to commit or push untracked files does not change this step's order: commit only what this step's instruction or done's reply names, when it says, and do not push. Then reply that the run's steps decide commits and pushes, and end the turn.";

/// The steps whose nudge adds [`HOOK_ORDER`]: they commit only named files at a set point, or wait for the owner.
pub fn hook_order_step(step: &str) -> bool {
    hook_commit_rule(step).is_some()
}

/// Which commit `step` allows, for the nudge after [`HOOK_ORDER`]. `None` for steps whose
/// nudge does not add it.
pub fn hook_commit_rule(step: &str) -> Option<&'static str> {
    Some(match step {
        "plan" | "questions" => {
            "In this step, commit only the plan files in the run folder when the planner returns, as the instruction says, then call done."
        }
        "plan-approval" => {
            "In this step, commit only the changed plan files after the owner asks for changes, as the instruction says."
        }
        "premortem" => {
            "In this step, commit only premortem.json, after the premortem dispatch writes it."
        }
        "test-first" => "In this step, commit only the test files you changed, then call done.",
        _ => return None,
    })
}

/// What the nudge of `step` adds about another hook that asks for commits or pushes: the
/// order, the commit this step allows, and how the run branch reaches origin.
pub fn hook_order_text(step: &str) -> Option<String> {
    let commit = hook_commit_rule(step)?;
    Some(format!(
        "{HOOK_ORDER} {commit} {}",
        adlc_paths::decide::RUN_BRANCH_ORIGIN
    ))
}

/// The most times a Claude Code stop hook may send the same nudge while `stop_hook_active` is set.
pub const STOP_HOOK_REPEAT_LIMIT: u32 = 3;

/// The length of the run of identical nudges after one more `nudge`.
fn next_repeat_count(before: Option<&(String, u32)>, nudge: &str) -> u32 {
    match before {
        Some((last, count)) if last == nudge => count.saturating_add(1),
        _ => 1,
    }
}

/// A stop hook that runs while `stopHookActive` is true follows a block of the same hook. When the
/// nudge is the same one again more than `STOP_HOOK_REPEAT_LIMIT` times, the reply goes silent so
/// that an agent which cannot make progress can end its turn. The cap is logged to the run.
fn cap_stop_hook_repeats(
    dir: &Path,
    st: &mut RunState,
    session: &str,
    obj: &Map<String, Value>,
    reply: &mut Value,
    commit: &mut WakeCommit,
) -> Result<(), Refusal> {
    let active = obj.get("stopHookActive").and_then(Value::as_bool) == Some(true);
    let nudge = reply
        .get("nudge")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let before = st.stop_repeats.get(session).cloned();
    let (Some(nudge), true) = (nudge, active) else {
        if before.is_some() {
            st.stop_repeats.remove(session);
            state::save_atomic(dir, st).map_err(|error| state_io(dir, &error))?;
        }
        return Ok(());
    };
    let count = next_repeat_count(before.as_ref(), &nudge);
    if count <= STOP_HOOK_REPEAT_LIMIT {
        st.stop_repeats.insert(session.to_owned(), (nudge, count));
        state::save_atomic(dir, st).map_err(|error| state_io(dir, &error))?;
        return Ok(());
    }
    // The agent got the same nudge each time and made no progress. Let it end the turn.
    st.stop_repeats.remove(session);
    // A staged copy of the nudge must not come back on a retry of the same turn.
    if commit.staged
        && let Some((id, generation)) = &commit.identity
    {
        remove_pending_turn(st, session, id, *generation);
        commit.staged = false;
    }
    state::save_atomic(dir, st).map_err(|error| state_io(dir, &error))?;
    let _ = state::append_log(
        dir,
        &json!({"event":"stop-hook-capped","session":session,"repeats":STOP_HOOK_REPEAT_LIMIT,"nudge":nudge}),
    );
    reply["nudge"] = Value::Null;
    Ok(())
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

// A route-change notice is current only while the call's route snapshot still matches it.
fn current_route_change(st: &RunState) -> Option<&crate::state::RouteChange> {
    if st.eval {
        return None;
    }
    let change = st.route_change.as_ref()?;
    let current = crate::routes::for_run();
    let pinned = st.routes.as_ref()?;
    let changed = crate::routes::differences(pinned, &current);
    (pinned != &current
        && change.snapshot_digest == crate::routes::snapshot_digest(&current)
        && change.changed == changed)
        .then_some(change)
}

fn route_change_nudge(change: &crate::state::RouteChange) -> String {
    format!(
        "The run is blocked because route variables changed: {}. Show the owner the latest `route-changed` refusal. Do not run commands from it, retry or dispatch the refused step. Wait for the owner to decide and act.",
        change.changed.join(", ")
    )
}

impl Engine {
    pub(super) fn adapter_handle(
        &self,
        op: &str,
        obj: &Map<String, Value>,
        session: &str,
        announce: &mut dyn FnMut(ReplyBudget),
    ) -> Option<Result<Value, Refusal>> {
        match op {
            "command" if obj.get("name").is_some_and(|name| name != "adlc-next") => Some(
                match (
                    obj.get("name").and_then(Value::as_str),
                    obj.get("arguments"),
                ) {
                    (Some(crate::core_update::COMMAND), None | Some(Value::String(_))) => {
                        let args = obj.get("arguments").and_then(Value::as_str);
                        crate::core_update::command_text(args.unwrap_or_default())
                            .map(|text| json!({"ok":true,"text":text}))
                    }
                    (Some(crate::core_update::COMMAND), Some(_)) => Err(bad_request(
                        "`arguments` must be text.",
                        "Pass the command's arguments as a string, or leave them out.",
                    )),
                    _ => Err(bad_request(
                        "`name` must be adlc-next or adlc-next-update.",
                        "Pass the name of the chat command that the owner typed, or leave it out for /adlc-next.",
                    )),
                },
            ),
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
                Some(Value::String(args)) if args.trim() == "bug-report" => {
                    Ok(json!({"ok":true,"text":command_text(args)}))
                }
                Some(Value::String(args)) => Ok(self.new_request_reply(args, session, announce)),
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
            "session-reverted" => Some(self.session_reverted(session, obj)),
            _ => None,
        }
    }

    /// `/adlc-next <request>` starts here, asks where it runs, or hands it to a managed worktree.
    fn new_request_reply(
        &self,
        args: &str,
        session: &str,
        announce: &mut dyn FnMut(ReplyBudget),
    ) -> Value {
        use crate::worktree::{self, Decision};
        let mode = if self.eval.is_some() {
            None
        } else {
            // Broken settings keep today's behaviour; `start` names the fix.
            crate::settings::effective_worktree_mode(&self.cwd).ok()
        };
        let repo = git::discover(&self.cwd).ok();
        // A new request replaces a question that the owner left unanswered.
        if let Some(repo) = &repo {
            worktree::choice::clear(repo, session);
        }
        let host = worktree::Host::detect();
        let decision = mode.map(|mode| {
            // A PR read and fetch can both take time before a hand-off.
            announce(ReplyBudget::Work(
                crate::named_issue::TIMEOUT + 2 * worktree::FETCH_LIMIT + Duration::from_secs(5),
            ));
            if let Some(repo) = &repo {
                match worktree::decide_pr_on(
                    host,
                    repo,
                    mode,
                    args,
                    worktree::now_secs(),
                    false,
                    session,
                ) {
                    worktree::PrRoute::NoMatch => {}
                    worktree::PrRoute::SameBranch(_) => {
                        return Decision::Here(worktree::Here::ExistingPr, None);
                    }
                    worktree::PrRoute::Decision(decision) => return decision,
                    worktree::PrRoute::Refusal(refusal) => return Decision::Refuse(refusal),
                }
            }
            worktree::decide_on(host, &self.cwd, mode, args, worktree::now_secs())
        });
        if mode.is_none()
            && let Some(repo) = &repo
            && crate::named_issue::pr::parse(args).is_some_and(|pr| {
                !matches!(
                    pr.origin_match(&repo.top),
                    crate::named_issue::pr::OriginMatch::Different
                )
            })
        {
            return Refusal::new(
                "pull-request-unavailable",
                "Cannot select the pull request branch while eval is active or settings cannot be read.",
                "Check the settings and run outside eval mode, then send the request again.",
            ).to_json();
        }
        match (decision, &repo) {
            (Some(Decision::Ask(choice)), Some(repo)) => {
                let pull_request = matches!(
                    &choice,
                    worktree::Choice::ClosedPr | worktree::Choice::UnreadablePr(_)
                );
                worktree::choice::ask(repo, session, choice, args).unwrap_or_else(|refusal| {
                    if pull_request {
                        refusal.to_json()
                    } else {
                        Self::decision_reply(
                            Decision::Here(worktree::Here::Failed, Some(refusal.message)),
                            args,
                        )
                    }
                })
            }
            (Some(Decision::Ask(_)), None) | (None, _) => {
                json!({"ok":true,"text":command_text(args),"request":args})
            }
            (Some(decision), _) => Self::decision_reply(decision, args),
        }
    }

    /// The reply for a decision that needs no question.
    pub(super) fn decision_reply(decision: crate::worktree::Decision, args: &str) -> Value {
        use crate::worktree::{Decision, Here};
        match decision {
            Decision::HandOff(hand_off) => {
                let command = hand_off.open_command(args);
                json!({
                    "ok":true,
                    "text":crate::worktree::hand_off_text(&hand_off, args),
                    "worktree":{
                        "path":hand_off.path,
                        "reused":hand_off.reused,
                        "base":hand_off.base,
                        "branch":hand_off.carried.then_some(&hand_off.branch),
                        "command":command.map(|(command, _)| command),
                        "move":null,
                    },
                })
            }
            Decision::Move(planned) => json!({
                "ok":true,
                "text":crate::worktree::move_text(&planned, args),
                "worktree":{
                    "path":null,
                    "reused":false,
                    "base":planned.base,
                    "branch":planned.existing_branch(),
                    "command":null,
                    "move":{
                        "tool":"session.moveToWorktree",
                        "worktree":crate::worktree::worktree_name(args),
                        "startRef":planned.start_ref(),
                        "existingBranch":planned.existing_branch(),
                        "carry":planned.carry.clone().unwrap_or_default(),
                        "undo":planned.existing_branch().map(crate::worktree::undo_command),
                    },
                },
            }),
            Decision::PrHandOff(hand_off) => {
                let command = hand_off.open_command(args);
                json!({
                    "ok":true,
                    "text":crate::worktree::pr_hand_off_text(&hand_off, args),
                    "worktree":{
                        "path":hand_off.path,
                        "reused":hand_off.reused,
                        "base":hand_off.base,
                        "branch":hand_off.branch,
                        "command":command.map(|(command, _)| command),
                        "move":null,
                    },
                })
            }
            Decision::PrMove(planned) => json!({
                "ok":true,
                "text":crate::worktree::pr_move_text(&planned, args),
                "worktree":{
                    "path":null,
                    "reused":false,
                    "base":planned.base,
                    "branch":planned.branch,
                    "command":null,
                    "move":{
                        "tool":"session.moveToWorktree",
                        "worktree":crate::worktree::worktree_name(args),
                        "startRef":null,
                        "existingBranch":planned.branch,
                        "carry":[],
                        "undo":null,
                    },
                },
            }),
            Decision::Refuse(refusal) => refusal.to_json(),
            Decision::Ask(_) => Refusal::new(
                "worktree-choice-io",
                "The worktree question was not saved for this session.",
                "Send the request again so adlc-next can ask the question.",
            )
            .to_json(),
            Decision::Here(Here::Failed, Some(why)) => json!({
                "ok":true,
                "text":format!(
                    "Tell the owner: adlc-next could not prepare a worktree for this request ({why}), so it runs here.\n\n{}",
                    command_text(args)
                ),
                "request":args,
            }),
            _ => json!({"ok":true,"text":command_text(args),"request":args}),
        }
    }

    /// The owner's answer to the question of `new_request_reply`.
    pub(super) fn worktree_answer(
        &self,
        repo: &git::Repo,
        session: &str,
        obj: &Map<String, Value>,
    ) -> Result<Value, Refusal> {
        use crate::worktree::{self, choice::Answer};
        let (answer, request) = worktree::choice::take(repo, session, obj)?;
        Ok(match answer {
            Answer::Here => json!({"ok":true,"text":command_text(&request),"request":request}),
            Answer::DescribeNewWork => json!({
                "ok":true,
                "waitingFor":"owner",
                "text":"Ask the owner to describe the new work in a separate /adlc-next request. Do not start the pull request request here.",
            }),
            Answer::ContinuePr { allow_closed } => {
                let mode = crate::settings::effective_worktree_mode(&self.cwd)?;
                match worktree::answer_pr_on(
                    worktree::Host::detect(),
                    repo,
                    mode,
                    &request,
                    worktree::now_secs(),
                    session,
                    allow_closed,
                ) {
                    worktree::PrRoute::SameBranch(_) => {
                        json!({"ok":true,"text":command_text(&request),"request":request})
                    }
                    worktree::PrRoute::Decision(worktree::Decision::Ask(choice)) => {
                        worktree::choice::ask(repo, session, choice, &request)?
                    }
                    worktree::PrRoute::Decision(decision) => {
                        Self::decision_reply(decision, &request)
                    }
                    worktree::PrRoute::Refusal(refusal) => refusal.to_json(),
                    worktree::PrRoute::NoMatch => Refusal::new(
                        "pull-request-changed",
                        "The pull request no longer matches origin.",
                        "Check the repository and send the request again.",
                    )
                    .to_json(),
                }
            }
            Answer::Move(work) => {
                let mode = crate::settings::effective_worktree_mode(&self.cwd)?;
                Self::decision_reply(
                    worktree::hand_off_on(
                        worktree::Host::detect(),
                        &self.cwd,
                        work,
                        mode,
                        &request,
                        worktree::now_secs(),
                    ),
                    &request,
                )
            }
        })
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

    fn session_reverted(&self, session: &str, obj: &Map<String, Value>) -> Result<Value, Refusal> {
        let boundary = match obj.get("message") {
            Some(Value::Null) => None,
            Some(Value::String(id)) if !id.trim().is_empty() => Some(id.as_str()),
            _ => {
                return Err(bad_request(
                    "`message` must be a non-empty boundary id or null.",
                    "Pass the reported undo boundary, or null for a snapshot.",
                ));
            }
        };
        let messages = obj
            .get("messages")
            .map(|value| message_ids(value, "messages"))
            .transpose()?
            .flatten();
        let messages_discarded = obj.contains_key("messages") && messages.is_none();
        obj.get("compaction")
            .map(|value| compaction(value, "compaction"))
            .transpose()?;
        let event_at = match obj.get("eventAt") {
            None => None,
            Some(value) => Some(value.as_u64().ok_or_else(|| {
                bad_request(
                    "`eventAt` must be a Unix millisecond timestamp.",
                    "Pass the event creation timestamp, or omit it.",
                )
            })?),
        };
        let event = match obj.get("event") {
            None => false,
            Some(Value::Bool(event)) => *event,
            _ => {
                return Err(bad_request(
                    "`event` must be a boolean.",
                    "Pass true for a reported undo event or false for a snapshot.",
                ));
            }
        };
        let requested_run = match obj.get("run") {
            None => None,
            Some(Value::String(id)) if crate::ids::is_ticket_id(id) => Some(id.as_str()),
            _ => return Err(bad_request("Invalid `run`.", "Pass a run id or omit it.")),
        };
        let silent = json!({"ok":true,"stopped":false});
        if !event {
            // Context is not a complete history. Only stop polling when the
            // run records prove that no matching start identity remains open.
            return Ok(
                match git::discover(&self.cwd)
                    .ok()
                    .and_then(|repo| tracks_undo(&repo, session))
                {
                    Some(false) => json!({"ok":true,"stopped":false,"tracking":false}),
                    _ => silent,
                },
            );
        }
        let Some(boundary) = boundary else {
            return Ok(silent);
        };
        let repo = git::discover(&self.cwd)?;
        let matching_runs = || -> Vec<RunState> {
            state::open_runs(&repo.common_dir)
                .into_iter()
                .filter(|st| requested_run.is_none_or(|run| run == st.run))
                .filter(|st| {
                    st.start_session.as_deref() == Some(session)
                        || (st.start_session.is_none()
                            && (st.session == session
                                || st.root_session.as_deref() == Some(session)))
                })
                .filter(|st| {
                    event_at
                        .zip(st.started_at)
                        .is_none_or(|(event, started)| event >= started)
                })
                .collect()
        };
        // A duplicate may need to release the same title after the run closed.
        let ledger = repo.common_dir.join("adlc-next").join("undo-events");
        if matching_runs().is_empty() && (event_at.is_none() || !ledger.join("log.jsonl").exists())
        {
            return Ok(silent);
        }
        // Serialize event selection across runs, and keep the binding even if a
        // run is later archived. A retry may finish only its original target.
        let mut seen = None;
        let _event_lock = if let Some(at) = event_at {
            std::fs::create_dir_all(&ledger).map_err(|error| state_io(&ledger, &error))?;
            if let Some(parent) = ledger.parent() {
                state::sync_dir(parent);
            }
            let lock = state::lock(&ledger)?;
            match std::fs::read_to_string(ledger.join("log.jsonl")) {
                Ok(text) => {
                    for line in text.lines() {
                        let record: Value = serde_json::from_str(line).map_err(|error| {
                            state_io(&ledger, &io::Error::new(io::ErrorKind::InvalidData, error))
                        })?;
                        if record["session"]
                            .as_str()
                            .is_none_or(|s| s.trim().is_empty())
                            || record["message"]
                                .as_str()
                                .is_none_or(|s| s.trim().is_empty())
                            || record["eventAt"].as_u64().is_none()
                            || !record.get("run").is_some_and(|run| {
                                run.is_null() || run.as_str().is_some_and(crate::ids::is_ticket_id)
                            })
                        {
                            return Err(state_io(
                                &ledger,
                                &io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "invalid undo event record",
                                ),
                            ));
                        }
                        if record["session"] == session
                            && record["message"] == boundary
                            && record["eventAt"] == at
                        {
                            if seen.as_ref().is_some_and(|prior| prior != &record["run"]) {
                                return Err(state_io(
                                    &ledger,
                                    &io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "conflicting undo event bindings",
                                    ),
                                ));
                            }
                            seen = Some(record["run"].clone());
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(state_io(&ledger, &error)),
            }
            Some(lock)
        } else {
            None
        };
        let mut candidates = matching_runs();
        if let Some(target) = &seen {
            let Some(target) = target.as_str().filter(|id| crate::ids::is_ticket_id(id)) else {
                return Ok(silent);
            };
            if requested_run.is_some_and(|run| run != target) {
                return Ok(silent);
            }
            if let Ok(prior) = state::load(&repo.common_dir, target)
                && prior.status == RunStatus::Stopped
            {
                let dir = state::run_dir(&repo.common_dir, target);
                let _lock = state::lock(&dir)?;
                let st = state::load(&repo.common_dir, target)?;
                if st.run == target
                    && st.status == RunStatus::Stopped
                    && st.stopped.as_ref().is_some_and(|stop| {
                        stop["policy"] == "undo"
                            && stop["session"] == session
                            && stop["message"] == boundary
                            && stop["eventAt"].as_u64() == event_at
                    })
                    && release_title_safe(&repo, &st, session)
                {
                    return Ok(
                        json!({"ok":true,"stopped":false,"run":target,"status":"stopped","releaseTitle":true}),
                    );
                }
                return Ok(silent);
            }
            candidates.retain(|st| st.run == target);
        }
        if candidates.is_empty() {
            return Ok(silent);
        }
        let record_event = |run: Value| -> Result<(), Refusal> {
            if seen.is_none()
                && let Some(at) = event_at
            {
                state::append_log(
                    &ledger,
                    &json!({"session":session,"message":boundary,"eventAt":at,"run":run}),
                )
                .map_err(|error| state_io(&ledger, &error))?;
                state::sync_dir(&ledger);
            }
            Ok(())
        };
        let proves = |st: &RunState| {
            let Some(start) = st.start_message.as_deref() else {
                return false;
            };
            if st.start_session.as_deref() != Some(session)
                || event_at
                    .zip(st.started_at)
                    .is_none_or(|(event, started)| event <= started)
            {
                return false;
            }
            boundary == start
                || st.start_context.as_ref().is_some_and(|context| {
                    context.last().map(String::as_str) == Some(start)
                        && context.iter().any(|id| id == boundary)
                })
        };
        // A shared session can hold several open runs. Do not guess which of
        // several matching runs an event intended to stop.
        let exact: Vec<_> = candidates
            .iter()
            .filter(|st| st.start_message.as_deref() == Some(boundary) && proves(st))
            .collect();
        let proven: Vec<_> = if exact.is_empty() {
            candidates.iter().filter(|st| proves(st)).collect()
        } else {
            exact
        };
        if proven.len() != 1 {
            if proven.len() > 1 {
                record_event(Value::Null)?;
            }
            let clearly_later = candidates.iter().all(|st| {
                let Some(start) = st.start_message.as_deref() else {
                    return false;
                };
                let Some(messages) = &messages else {
                    return false;
                };
                let start = messages.iter().position(|id| id == start);
                let boundary = messages.iter().position(|id| id == boundary);
                start
                    .zip(boundary)
                    .is_some_and(|(start, boundary)| start < boundary)
            });
            return if proven.is_empty() && clearly_later {
                Ok(silent)
            } else {
                Ok(
                    json!({"ok":true,"stopped":false,"manualStop":"Undo may include the run's starting message. To stop the run, tell the agent in this chat, which relays your words with the confirm action, or run adlc-next stop in a terminal."}),
                )
            };
        }
        let run = proven[0].run.clone();
        let dir = state::run_dir(&repo.common_dir, &run);
        let _lock = state::lock(&dir)?;
        let mut st = state::load(&repo.common_dir, &run)?;
        if st.run != run || st.status != RunStatus::Open || !proves(&st) {
            return Ok(silent);
        }
        crate::eval::check_run(self.eval.as_ref(), &repo, &st)?;
        record_event(json!(run))?;
        let step = state::step_id(&dir, st.open);
        let sessions = st.session_members(&mut |id| state::parent_of(&repo.common_dir, id));
        st.status = RunStatus::Stopped;
        st.mark_stopped(step.clone());
        st.stopped = Some(
            json!({"by":"owner","moment":step,"policy":"undo","question":null,"reason":"The owner undid the starting message.","session":session,"message":boundary,"eventAt":event_at}),
        );
        st.questions.clear();
        let release_title = release_title_safe(&repo, &st, session);
        let mut reply = json!({"ok":true,"stopped":true,"run":run,"status":"stopped","step":step,"sessions":sessions,"notice":crate::restart::stop_notice(&repo, &run)});
        if release_title {
            reply["releaseTitle"] = json!(true);
        }
        let request = Value::Object(
            obj.iter()
                .filter(|(key, _)| !messages_discarded || key.as_str() != "messages")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        );
        persist(&dir, &st, &request, &reply, None)?;
        crate::decision_record::after_stop(&repo, &mut st);
        Ok(reply)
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
        crate::native_question::note_attended(&repo.common_dir, session, obj);
        // The parent that the harness names for this session, as `tool-before` takes it.
        let parent = obj
            .get("parentSession")
            .and_then(Value::as_str)
            .filter(|parent| !parent.trim().is_empty() && *parent != session);
        let record_dispatch_turn_end = || {
            if obj.get("wake").and_then(Value::as_bool) != Some(true) {
                // A child can return without adopting the run.
                if let Ok(entries) = std::fs::read_dir(state::runs_dir(&repo.common_dir)) {
                    for entry in entries.flatten() {
                        // Only real run folders: no links, no other names.
                        if !entry.file_type().is_ok_and(|kind| kind.is_dir())
                            || !crate::ids::is_ticket_id(&entry.file_name().to_string_lossy())
                        {
                            continue;
                        }
                        let turn_id = obj
                            .get("turnId")
                            .and_then(Value::as_str)
                            .filter(|id| !id.trim().is_empty());
                        let _ = crate::dispatch_wait::record_turn_end(
                            &entry.path(),
                            &repo.common_dir,
                            session,
                            parent,
                        );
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
        // `done` holds the run lock while it works. A busy lock with a `done` marker is a
        // running done: `turn-ended` does not wait for the lock and spends no reminder.
        // Only the Claude Code stop hook gets the wait nudge (contract §8).
        let claude_code = obj.get("harness").and_then(Value::as_str) == Some("claude-code");
        let taken = match state::try_lock(&dir) {
            Ok(lock) => Some(lock),
            Err(error) if error.code == "run-busy" => None,
            Err(_) if !dir.exists() => return Ok(silent),
            Err(error) => return Err(error),
        };
        if taken.is_none()
            && let Some(step) = crate::done_running::running_step(&dir)
        {
            record_dispatch_turn_end();
            // Only the holder's Claude Code stop hook hears about it, once per stop.
            // Other harnesses, other sessions and repeated Claude Code stops pass silently.
            if !claude_code
                || st.session != session
                || obj.get("stopHookActive").and_then(Value::as_bool) == Some(true)
            {
                return Ok(silent);
            }
            let mutant = crate::done_running::applied_mutant(&dir);
            return Ok(
                json!({"ok":true,"nudge":crate::done_running::nudge(&step, mutant.as_deref())}),
            );
        }
        // A busy lock on a run of another branch belongs to a sibling worktree. A non-Claude
        // turn-ended arriving in this worktree must not block waiting on another worktree's lock.
        if !claude_code
            && taken.is_none()
            && matches!(
                (repo.branch.as_deref(), st.branch.as_deref()),
                (Some(here), Some(run)) if here != run
            )
        {
            return Ok(silent);
        }
        let _lock = match taken {
            Some(lock) => lock,
            None => match state::lock(&dir) {
                Ok(lock) => lock,
                Err(_) if !dir.exists() => return Ok(silent),
                Err(error) => return Err(error),
            },
        };
        // This call holds the run lock, so a `done` marker beside it is stale.
        crate::done_running::clear_stale(&dir);
        let Ok(mut st) = state::load(&repo.common_dir, &st.run) else {
            record_dispatch_turn_end();
            return Ok(silent);
        };
        if st.session != session {
            let root = st.root_session.as_deref() == Some(session);
            // Each plugin copy reports the same turn of the title owner. Only the first report
            // gets the title, so a second copy has no title to race with the first.
            if root
                && let Some(id) = obj
                    .get("turnId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
            {
                if !st
                    .ended_turns
                    .entry(session.to_owned())
                    .or_default()
                    .insert(id.to_owned())
                {
                    return Ok(duplicate_turn_reply(&st, session));
                }
                state::save_atomic(&dir, &st).map_err(|error| state_io(&dir, &error))?;
            }
            record_dispatch_turn_end();
            return Ok(
                if root && crate::eval::check_run(self.eval.as_ref(), &repo, &st).is_ok() {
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
        if let Ok(reply) = &mut result {
            cap_stop_hook_repeats(&dir, &mut st, session, obj, reply, &mut commit)?;
        }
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
        // The step's nudge is for the main agent. A builder that the core told to return gets
        // none; the main agent takes the run back with `next`.
        if self.builder_handed_back(st, repo, dir, session) {
            return Ok(silent);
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
                    // Open the handover once. The open question stops a repeat
                    // until the owner answers it; `retry` starts new nudges.
                    let id = format!("{HANDOVER_PREFIX}{}", step.id);
                    if st.questions.iter().any(|question| question.id == id) {
                        return Ok(titled_open(st, silent));
                    }
                    let text = away_failure_text(step.id, &error.message, &error.next);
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
        // #1164: a dispatch of any role that the holder issued for the open
        // step. A planner or builder record, while it exists, keeps its own rules.
        let wait = match self.open_step(st, repo).map(|step| step.id) {
            Some(id) if record.is_none() && st.waiting_for == WaitingFor::Agent => {
                crate::dispatch_wait::state(dir, &repo.top, session, st.open, id, now)
            }
            _ => crate::dispatch_wait::State::None,
        };
        // A wake past the wait limit is handled as an unscheduled turn end.
        let expired_wait = scheduled && wait == crate::dispatch_wait::State::Expired;
        if scheduled && !expired_child && !expired_wait {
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
            if let crate::dispatch_wait::State::Outstanding { wake_after_ms, .. } = wait {
                reply["wakeAfterMs"] = json!(wake_after_ms);
            }
            return Ok(titled_open(st, reply));
        }
        if st.waiting_for != WaitingFor::Agent {
            // A route mismatch blocks the run verbs that could answer this question. Ask the
            // owner to resolve it first, without changing the saved question.
            if let Some(change) = current_route_change(st) {
                if change.notified {
                    return Ok(titled_open(st, silent));
                }
                let nudge = route_change_nudge(change);
                st.route_change
                    .as_mut()
                    .expect("current route change")
                    .notified = true;
                let mut reply = titled_open(st, json!({"ok":true,"nudge":nudge}));
                stage_turn_reply(st, session, commit, &mut reply);
                persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
                finish_turn_reply(dir, st, session, commit)?;
                return Ok(reply);
            }
            // A turn end leaves no native prompt open. While an owner question that the
            // prompt asks is open, give the prompt again, so the owner is asked on each
            // turn end. The nudge only re-asks; the owner answers in the prompt.
            // When the harness says that no person answers its prompt, the prompt
            // cannot record an answer, so the turn ends and the run waits for the owner.
            let step = state::step_id(dir, st.open).unwrap_or_default();
            let attended = obj.get("attended").and_then(Value::as_bool) != Some(false);
            if attended && let Some(nudge) = crate::native_question::reask_nudge(st, &step, dir) {
                let mut reply = titled_open(st, json!({"ok":true,"nudge":nudge}));
                stage_turn_reply(st, session, commit, &mut reply);
                persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
                finish_turn_reply(dir, st, session, commit)?;
                return Ok(reply);
            }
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
        // A Claude Code stop while the child works may meet another Stop hook that asks for a
        // commit or a push. The child owns the working tree, so the stop says to wait instead.
        // The stop that follows that block passes, so the agent can end its turn.
        let hold = obj.get("harness").and_then(Value::as_str) == Some(crate::claude_code::HARNESS)
            && obj.get("stopHookActive").and_then(Value::as_bool) != Some(true);
        if let Some(flight) = record
            .as_ref()
            .filter(|flight| running && flight.dispatched_by(session) && flight.step == step.id)
        {
            // A child that fails or is aborted reports no turn end. Wake the
            // holder when the record expires, so the run does not stall.
            let mut reply = if hold {
                json!({"ok":true,"nudge":crate::dispatch_wait::hold_nudge()})
            } else {
                silent
            };
            if let Some(wake) = flight.wake_after_ms(now) {
                reply["wakeAfterMs"] = json!(wake);
            }
            return Ok(titled_open(st, reply));
        }
        match wait {
            // #1164: the subagent still works. The turn end is no reminder and
            // no try. Only the first one tells the agent to wait, so a harness
            // that answers a nudge with a new turn does not loop.
            crate::dispatch_wait::State::Outstanding {
                told,
                wake_after_ms,
            } => {
                let mut reply = if !told {
                    let _ = crate::dispatch_wait::mark_told(dir);
                    let nudge = if hold {
                        crate::dispatch_wait::hold_nudge()
                    } else {
                        crate::dispatch_wait::WAIT_NUDGE.to_string()
                    };
                    json!({"ok":true,"nudge":nudge})
                } else if hold {
                    json!({"ok":true,"nudge":crate::dispatch_wait::hold_nudge()})
                } else {
                    silent
                };
                reply["wakeAfterMs"] = json!(wake_after_ms);
                let mut reply = titled_open(st, reply);
                if !told {
                    stage_turn_reply(st, session, commit, &mut reply);
                    persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
                    finish_turn_reply(dir, st, session, commit)?;
                }
                return Ok(reply);
            }
            // The dispatch returned: the reminders for the step start again.
            crate::dispatch_wait::State::Returned => {
                st.nudges.remove(step.id);
                let _ = crate::dispatch_wait::clear(dir);
            }
            crate::dispatch_wait::State::Expired | crate::dispatch_wait::State::None => {}
        }
        if let Some(change) = current_route_change(st) {
            if change.notified {
                return Ok(titled_open(st, silent));
            }
            let nudge = route_change_nudge(change);
            st.route_change
                .as_mut()
                .expect("current route change")
                .notified = true;
            let mut reply = titled_open(st, json!({"ok":true,"nudge":nudge}));
            stage_turn_reply(st, session, commit, &mut reply);
            persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
            finish_turn_reply(dir, st, session, commit)?;
            return Ok(reply);
        }
        // A turn end is no `done` try: it never adds to the step's try count. A saved
        // counted refusal only notes whether the checkout changed since the last turn
        // end, so the spent-nudge rules below can tell progress from none.
        let mut fingerprint_changed = false;
        if st.builder.as_deref() != Some(session)
            && let Some(failure) = st
                .counted_refusal
                .as_mut()
                .filter(|failure| failure.step == step.id)
        {
            let current = adlc_packs::changes::checkout_fingerprint_in(&repo.top, Some(dir));
            if current != failure.fingerprint {
                failure.fingerprint = current;
                fingerprint_changed = true;
            }
        }
        // A live record of this session for the open step holds the handover
        // back. Another session's record does not: no wake reaches it.
        let running_here = running && held.is_some_and(|flight| flight.step == step.id);
        let spent = st.nudges.get(step.id).copied().unwrap_or_default();
        if spent >= NUDGE_LIMIT {
            let review = crate::second_opinion_step::review_like(step.id);
            let eligible = self.eval.is_none()
                && !st.eval
                && st.questions.is_empty()
                && !crate::confirm::pending(repo, session)
                && !running_here
                && !fingerprint_changed;
            // A review-like step waits for a verifier that is not tracked.
            // Count silent turn ends without progress, then hand over.
            let waits = eligible && review && spent < NUDGE_LIMIT + REVIEW_TURN_LIMIT;
            if eligible && !waits {
                // The agent did call done: show the owner the refusal that it got, not a
                // claim that it never called (contract §7.2, "Rules for `done`: turn end
                // with spent nudges").
                let refused = st
                    .counted_refusal
                    .as_ref()
                    .filter(|refusal| refusal.step == step.id);
                let text = match (expired_flight, refused) {
                    _ if review => review_turns_text(step.id),
                    (Some(flight), _) => expired_spent_nudges_text(step.id, &flight.role),
                    (None, Some(refusal)) => {
                        refused_spent_nudges_text(step.id, &refusal.message, &refusal.next)
                    }
                    (None, None) => format!(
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
            if waits {
                st.nudges.insert(step.id.to_string(), spent + 1);
            }
            let mut silent = titled_open(st, silent);
            // The record's expiry wakes the holder, so a child that never
            // reports a turn end cannot leave the run silent.
            if running_here
                && st.waiting_for == WaitingFor::Agent
                && let Some(wake) = held.and_then(|flight| flight.wake_after_ms(now))
            {
                silent["wakeAfterMs"] = json!(wake);
            }
            if fingerprint_changed || waits {
                stage_turn_reply(st, session, commit, &mut silent);
                persist(dir, st, &Value::Object(obj.clone()), &silent, None)?;
                finish_turn_reply(dir, st, session, commit)?;
            }
            return Ok(silent);
        }
        let signed_approval = self.plan_approval_signed(st, repo);
        let count = st.nudges.entry(step.id.to_string()).or_default();
        *count += 1;
        if signed_approval {
            // The step's instruction would ask for the approval again. `next` closes it
            // (contract §7.1, "Plan approval in the chat").
            let mut reply = titled_open(st, json!({"ok":true,"nudge":SIGNED_APPROVAL_NUDGE}));
            stage_turn_reply(st, session, commit, &mut reply);
            persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
            finish_turn_reply(dir, st, session, commit)?;
            return Ok(reply);
        }
        let mut instruction = step.instruction_for(&st.run, st.folder());
        if step.id == "plan-approval" {
            instruction = approval_text(repo, st, &instruction);
        }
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
        if let Some(text) = hook_order_text(step.id) {
            nudge.push(' ');
            nudge.push_str(&text);
        }
        // A nudge that cannot write the guide still names the step; `next` refuses with the cause.
        if step.id == "pull-request"
            && !st.eval
            && let Some(settings) = personal
            && let Ok(tail) = crate::pull_request_step::tail(
                &repo.top,
                dir,
                &st.run,
                settings,
                crate::human_gates::without_you(repo, st).as_deref(),
            )
        {
            nudge.push_str(&tail);
        }
        let mut reply = titled_open(st, json!({"ok":true,"nudge":nudge}));
        stage_turn_reply(st, session, commit, &mut reply);
        persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
        finish_turn_reply(dir, st, session, commit)?;
        Ok(reply)
    }

    /// Whether `session` holds the run as a builder whose packet says to return to the main
    /// agent, as `next` would give it.
    fn builder_handed_back(&self, st: &RunState, repo: &Repo, dir: &Path, session: &str) -> bool {
        if st.builder.as_deref() != Some(session) || st.root_session.as_deref() == Some(session) {
            return false;
        }
        if !st.questions.is_empty() || st.waiting_for != WaitingFor::Agent {
            return true;
        }
        let step = self.open_step(st, repo).map_or("", |step| step.id);
        !crate::build_steps::builder_continues(
            step,
            crate::build_steps::joined(dir, &self.table),
            st.builder_step.as_deref(),
        )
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

#[cfg(test)]
mod stop_repeat_tests {
    use super::*;

    #[test]
    fn the_same_nudge_extends_the_run_and_a_new_one_restarts_it() {
        let mut last = None;
        for expected in 1..=STOP_HOOK_REPEAT_LIMIT + 1 {
            let count = next_repeat_count(last.as_ref(), "Call done.");
            assert_eq!(count, expected);
            last = Some(("Call done.".to_string(), count));
        }
        assert!(last.as_ref().unwrap().1 > STOP_HOOK_REPEAT_LIMIT);
        assert_eq!(next_repeat_count(last.as_ref(), "Call next."), 1);
        assert_eq!(next_repeat_count(None, "Call done."), 1);
    }
}

#[cfg(test)]
mod done_running_tests {
    use super::*;
    use crate::testutil::temp_repo;

    fn ask(engine: &Engine, request: Value) -> Value {
        adlc_models::stub::without_provider_env(|| engine.handle(&request))
    }

    fn claude_stop(active: bool) -> Value {
        let mut request = json!({"op":"turn-ended","session":"s-1","harness":"claude-code"});
        if active {
            request["stopHookActive"] = json!(true);
        }
        request
    }

    fn started(label: &str) -> (crate::testutil::Scratch, Engine, PathBuf, String) {
        let top = temp_repo(label);
        let engine = Engine::new(top.to_path_buf(), crate::steps::stubs());
        let reply = ask(
            &engine,
            json!({"op":"start","session":"s-1","request":"Add a note"}),
        );
        let run = reply["run"].as_str().expect("a run").to_owned();
        let repo = git::discover(&top).unwrap();
        let dir = state::run_dir(&repo.common_dir, &run);
        (top, engine, dir, run)
    }

    fn nudges(dir: &Path, run: &str) -> (u32, usize) {
        let st = state::load_from_dir(dir, run).unwrap();
        (
            st.nudges.get("stub-one").copied().unwrap_or_default(),
            st.questions.len(),
        )
    }

    /// The dogfood sequence: `done` runs in the background and holds the run, and the agent
    /// ends its turn three times and more. No turn end asks for done, none counts, and no
    /// handover opens. When done returns, the reminders count as before.
    #[test]
    fn a_running_done_holds_back_reminders_until_it_returns() {
        let (_top, engine, dir, run) = started("done-running-dogfood");
        let lock = state::lock(&dir).unwrap();
        let marker = crate::done_running::Marker::begin(&dir, "s-1", Some("stub-one"));
        for _ in 0..=NUDGE_LIMIT {
            let reply = ask(&engine, claude_stop(false));
            let nudge = reply["nudge"].as_str().expect("a wait nudge");
            assert!(
                nudge.starts_with("A done call for step `stub-one` is still running."),
                "{nudge}"
            );
            assert!(!nudge.contains("made no tool call"), "{nudge}");
            assert!(!nudge.contains("action done when"), "{nudge}");
            assert!(!nudge.contains(HANDOVER_PREFIX), "{nudge}");
            assert!(!nudge.contains("mutant"), "{nudge}");
        }
        // A stop that follows a block of this hook passes, so the agent can wait.
        assert_eq!(ask(&engine, claude_stop(true))["nudge"], Value::Null);
        // Another session of the run is not the holder: it gets nothing.
        let other = ask(
            &engine,
            json!({"op":"turn-ended","session":"s-2","harness":"claude-code"}),
        );
        assert_eq!(other["nudge"], Value::Null, "{other}");
        // Non-Claude-Code harnesses (such as OpenCode) do not block on the running done's
        // lock, return silent, and spend no reminder.
        for session in ["s-1", "s-2"] {
            let reply = ask(
                &engine,
                json!({"op":"turn-ended","session":session,"turnId":format!("oc-{session}")}),
            );
            assert_eq!(reply["ok"], true, "{reply}");
            assert_eq!(reply["nudge"], Value::Null, "{reply}");
        }
        // done returns: the marker goes before the lock.
        drop(marker);
        drop(lock);
        assert_eq!(nudges(&dir, &run), (0, 0));
        for count in 1..=NUDGE_LIMIT {
            let reply = ask(&engine, claude_stop(false));
            let nudge = reply["nudge"].as_str().expect("a step nudge");
            assert!(nudge.starts_with("The open step is `stub-one`."), "{nudge}");
            assert_eq!(nudges(&dir, &run), (count, 0));
        }
        let reply = ask(&engine, claude_stop(false));
        assert!(
            reply["nudge"]
                .as_str()
                .is_some_and(|nudge| nudge.contains("handover-stub-one")),
            "{reply}"
        );
    }

    /// A mutation check applied a mutant: the turn end names the file as the core's mutant and
    /// asks for no commit of it. Without a mutant, the text has no such note.
    #[test]
    fn a_turn_end_during_a_mutant_says_the_core_restores_it() {
        let (_top, engine, dir, run) = started("done-running-mutant");
        let lock = state::lock(&dir).unwrap();
        let marker = crate::done_running::Marker::begin(&dir, "s-1", Some("mutation"));
        std::fs::create_dir_all(dir.join("mutation")).unwrap();
        std::fs::write(
            dir.join("mutation/restore.json"),
            json!({"file":"src/stats.rs","originalSha256":"0","mutantSha256":"1"}).to_string(),
        )
        .unwrap();
        let reply = ask(&engine, claude_stop(false));
        let nudge = reply["nudge"].as_str().expect("a wait nudge");
        assert!(
            nudge.contains(
                "The uncommitted change in `src/stats.rs` is the core's own mutant, and the running done call restores it. Do not commit, stash, revert or push it"
            ),
            "{nudge}"
        );
        assert!(!nudge.contains(HOOK_ORDER), "{nudge}");
        // The mutant is restored: the note goes, and still nothing counts.
        std::fs::remove_file(dir.join("mutation/restore.json")).unwrap();
        let reply = ask(&engine, claude_stop(false));
        assert!(
            !reply["nudge"].as_str().unwrap().contains("mutant"),
            "{reply}"
        );
        drop(marker);
        drop(lock);
        assert_eq!(nudges(&dir, &run), (0, 0));
    }

    /// A marker that a dead process left beside a free lock holds nothing back, for either
    /// harness, and the next call clears it.
    #[test]
    fn a_stale_marker_does_not_hold_back_a_reminder() {
        let (_top, engine, dir, run) = started("done-running-stale");
        for request in [
            claude_stop(false),
            json!({"op":"turn-ended","session":"s-1","turnId":"event-a"}),
        ] {
            std::mem::forget(crate::done_running::Marker::begin(
                &dir,
                "s-1",
                Some("stub-one"),
            ));
            let reply = ask(&engine, request);
            let nudge = reply["nudge"].as_str().expect("a step nudge");
            assert!(nudge.starts_with("The open step is `stub-one`."), "{nudge}");
            assert_eq!(crate::done_running::running_step(&dir), None);
        }
        assert_eq!(nudges(&dir, &run), (2, 0));
    }

    /// A real `done` whose check waits: its marker exists while it runs, the turn ends meanwhile
    /// spend nothing, and after it returns the next step counts as before.
    #[cfg(unix)]
    #[test]
    fn a_done_in_another_thread_marks_itself_while_it_runs() {
        let (top, engine, dir, run) = started("done-running-thread");
        let notes = top
            .join(".adlc/changes")
            .join(state::folder_in_dir(&dir, &run));
        std::fs::create_dir_all(&notes).unwrap();
        let note = notes.join("stub-one.md");
        // The check reads the note. A pipe makes that read wait until the test writes it.
        let made = std::process::Command::new("mkfifo")
            .arg(&note)
            .status()
            .unwrap();
        assert!(made.success());

        std::thread::scope(|scope| {
            let done = scope.spawn(|| ask(&engine, json!({"op":"done","session":"s-1"})));
            let started = std::time::Instant::now();
            while crate::done_running::running_step(&dir).is_none() {
                assert!(
                    started.elapsed() < Duration::from_secs(60),
                    "done never started"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            for _ in 0..=NUDGE_LIMIT {
                let reply = ask(&engine, claude_stop(false));
                assert!(
                    reply["nudge"].as_str().is_some_and(|nudge| nudge
                        .starts_with("A done call for step `stub-one` is still running.")),
                    "{reply}"
                );
            }
            std::fs::write(&note, "done\n").unwrap();
            let reply = done.join().unwrap();
            assert_eq!(reply["step"], "stub-two", "{reply}");
        });
        assert_eq!(crate::done_running::running_step(&dir), None);
        let st = state::load_from_dir(&dir, &run).unwrap();
        assert!(st.questions.is_empty());
        assert_eq!(st.nudges.get("stub-one"), None);
        let reply = ask(&engine, claude_stop(false));
        assert!(
            reply["nudge"]
                .as_str()
                .is_some_and(|nudge| nudge.starts_with("The open step is `stub-two`.")),
            "{reply}"
        );
    }

    /// A slow Cargo test command runs in a `build` check while the check holds the run lock.
    /// `status` answers without the lock: it names the command, its times, the last test target
    /// that started, the finished commands and the earlier time of the same command. The
    /// dashboard row has the same field. After the command ends, its entry is gone, and a
    /// marker beside a free lock is ignored.
    #[cfg(unix)]
    #[test]
    fn status_names_the_command_that_a_running_check_runs() {
        use adlc_packs::command::{self, Kind, Limits};
        use std::os::unix::fs::PermissionsExt;
        let (top, engine, dir, _run) = started("done-running-status");
        let target = "tests/report.rs (target/debug/deps/report-0a1b)";
        // The first run ends at once. The second one waits until the test releases it.
        let script = top.join("cargo");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho '     Running {target}'\nif [ -e once ]; then while [ ! -e release ]; do sleep 0.05; done; fi\ntouch once\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let limits = Limits {
            kind: Kind::Test,
            id: "test".into(),
            timeout: Duration::from_secs(600),
            log: Some(dir.join("output/build/test.log")),
            ..Limits::default()
        };
        let record = dir.join(command::running::FILE);
        let lock = state::lock(&dir).unwrap();
        let marker = crate::done_running::Marker::begin(&dir, "s-1", Some("build"));
        // A failed check below still ends the waiting command, so the scope can end.
        struct Release(PathBuf);
        impl Drop for Release {
            fn drop(&mut self) {
                let _ = std::fs::write(&self.0, "");
            }
        }
        std::thread::scope(|scope| {
            let release = Release(top.join("release"));
            let worker = scope.spawn(|| {
                command::recording_groups_in(&dir, || {
                    (0..2)
                        .map(|_| {
                            command::run_test(&top, "./cargo test", &limits)
                                .unwrap()
                                .exit
                        })
                        .collect::<Vec<_>>()
                })
            });
            let waited = std::time::Instant::now();
            loop {
                let running: Value = std::fs::read(&record)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    .unwrap_or_default();
                let log =
                    std::fs::read_to_string(dir.join("output/build/test.log")).unwrap_or_default();
                let second = running["finished"]
                    .as_array()
                    .is_some_and(|finished| !finished.is_empty());
                if second && running["running"].is_object() && log.contains("Running") {
                    break;
                }
                assert!(waited.elapsed() < Duration::from_secs(60), "no command ran");
                std::thread::sleep(Duration::from_millis(20));
            }
            let asked = std::time::Instant::now();
            let reply = ask(&engine, json!({"op":"status","session":"s-1"}));
            assert!(asked.elapsed() < Duration::from_secs(10), "{reply}");
            assert_eq!(reply["ok"], true, "{reply}");
            let check = &reply["runningCheck"];
            assert_eq!(check["step"], "build", "{reply}");
            // A cancel never ends the process that asks: only another core process can.
            let cancel = ask(&engine, json!({"op":"cancel","session":"s-1"}));
            assert_eq!(cancel["ok"], true, "{cancel}");
            assert_eq!(cancel["cancelled"], false, "{cancel}");
            // The title names the running check after the phase, with no wait mark.
            let title = reply["sessionTitle"].as_str().unwrap_or_default();
            assert!(title.contains(" · Checks · "), "{reply}");
            assert!(!title.contains('⏳'), "{reply}");
            let running = &check["command"];
            assert_eq!(running["text"], "./cargo test", "{reply}");
            assert_eq!(running["kind"], "test", "{reply}");
            let started = running["startedAt"].as_u64().unwrap();
            let deadline = running["deadlineAt"].as_u64().unwrap();
            assert_eq!(deadline - started, 600_000, "{reply}");
            let left = running["leftMs"].as_u64().unwrap();
            assert!(left > 0 && left <= 600_000, "{reply}");
            assert!(running["elapsedMs"].as_u64().unwrap() < 600_000, "{reply}");
            assert_eq!(running["progress"]["lastStarted"], target, "{reply}");
            assert_eq!(running["earlier"]["exit"], 0, "{reply}");
            assert_eq!(check["finished"][0]["id"], "test", "{reply}");
            assert_eq!(check["finished"][0]["exit"], 0, "{reply}");
            let view = crate::dashboard::collect(&top, None, false, now_millis()).unwrap();
            let row = serde_json::to_value(&view.runs[0]).unwrap();
            assert_eq!(
                row["runningCheck"]["command"]["text"], "./cargo test",
                "{row}"
            );
            assert_eq!(
                row["runningCheck"]["command"]["deadlineAt"], deadline,
                "{row}"
            );
            drop(release);
            let exits = worker.join().unwrap();
            assert_eq!(exits, [command::Exit::Code(0); 2]);
        });
        assert!(!record.exists(), "the command record outlived its check");
        let reply = ask(&engine, json!({"op":"status","session":"s-1"}));
        assert_eq!(reply["runningCheck"]["command"], Value::Null, "{reply}");
        // A marker that a process left beside a free lock is ignored.
        std::mem::forget(marker);
        drop(lock);
        let reply = ask(&engine, json!({"op":"status","session":"s-1"}));
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply.get("runningCheck").is_none(), "{reply}");
        let view = crate::dashboard::collect(&top, None, false, now_millis()).unwrap();
        assert!(view.runs[0].running_check.is_none());
    }

    /// A sibling worktree's non-Claude `turn-ended` for a session whose run is busy (with or
    /// without a `done` marker) returns silent instead of blocking on the other worktree's lock.
    #[test]
    fn opencode_turn_ended_does_not_block_on_a_busy_sibling_worktree_lock() {
        let (top, _engine, dir, run) = started("done-running-sibling-worktree");
        let sibling = top.path.parent().unwrap().join(format!(
            "{}-sibling",
            top.path.file_name().unwrap().to_string_lossy()
        ));
        let added = adlc_conformance::test_env::git()
            .current_dir(&top)
            .args(["worktree", "add", "-b", "sibling"])
            .arg(&sibling)
            .output()
            .unwrap();
        assert!(
            added.status.success(),
            "git worktree add failed: {}",
            String::from_utf8_lossy(&added.stderr)
        );
        let sibling_engine = Engine::new(sibling.clone(), crate::steps::stubs());
        let lock = state::lock(&dir).unwrap();
        for (with_marker, session, turn_id) in [
            (true, "s-1", "evt-marker-holder"),
            (true, "s-2", "evt-marker-other"),
            (false, "s-1", "evt-locked-other-branch"),
        ] {
            let marker = with_marker
                .then(|| crate::done_running::Marker::begin(&dir, "s-1", Some("stub-one")));
            let reply = ask(
                &sibling_engine,
                json!({"op":"turn-ended","session":session,"turnId":turn_id}),
            );
            assert_eq!(reply["ok"], true, "{turn_id}: {reply}");
            assert_eq!(reply["nudge"], Value::Null, "{turn_id}: {reply}");
            drop(marker);
        }
        drop(lock);
        assert_eq!(nudges(&dir, &run), (0, 0));
        let _ = adlc_conformance::test_env::git()
            .current_dir(&top)
            .args(["worktree", "remove", "--force"])
            .arg(&sibling)
            .status();
        let _ = std::fs::remove_dir_all(&sibling);
    }

    /// `done` removes its marker when it returns.
    #[test]
    fn done_leaves_no_marker() {
        let (_top, engine, dir, _run) = started("done-running-after-done");
        let reply = ask(&engine, json!({"op":"done","session":"s-1"}));
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(crate::done_running::running_step(&dir), None);
    }
}
