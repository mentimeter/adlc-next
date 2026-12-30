//! Adapter requests and capability names (contract 8).
use super::*;

pub const ADAPTER_OPS: [&str; 8] = [
    "command",
    "turn-ended",
    "leader-notice",
    "tool-after",
    "usage",
    "session-reverted",
    "next-snapshot",
    "status-snapshot",
];
pub const NUDGE_LIMIT: u32 = 3;
/// Silent turn ends at a review-like step after its nudges are spent, before
/// the owner handover opens. A verifier is not tracked, so this bounds the
/// wait by turns without progress instead.
pub const REVIEW_TURN_LIMIT: u32 = 10;
/// A turn end this soon after a reminder, with no request from the session between, gets no
/// reminder. A wake at the end of this time handles it as a turn end instead.
pub const NUDGE_SPACING_MS: u64 = 60_000;
/// How long an open owner decision keeps the agent's turn ends silent (contract §8, "Turn ended
/// and nudges"). After it, the turn ends get the normal reminders, so a decision that nobody
/// takes still reaches the handover.
pub const DECISION_HOLD_MS: u64 = 10 * 60_000;
/// The sentence that every reminder after the first adds.
pub const OWN_QUESTION: &str = "A question that you ask the owner in your own words does not pause the run. Only ADLC's questions and confirmations wait for the owner.";
/// The sentence that a repeated reminder with no change adds beside `OWN_QUESTION`.
pub const NO_CHANGE: &str =
    "Nothing changed since the last reminder, so write no message to the owner about it.";
pub const CAPABILITIES: [&str; 16] = [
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
    "triageDispatch",
    "triageStart",
    "judgeDispatch",
    "nativeQuestion",
    "notifyTool",
];

/// The hint on every start with no request. The OpenCode adapter's `context` field holds it too.
pub const RETROACTIVE_HINT: &str = crate::start_context::retroactive_hint!();

/// The command text for `/adlc-next` with no argument when the branch has
/// unchecked commits and no run.
pub const START_RETROACTIVE: &str = concat!(
    "Call adlc_next with action start and no request, to check the commits on this branch. ",
    crate::start_context::retroactive_hint!(),
);

pub fn command_text(arguments: &str) -> String {
    // A fresh session that a long chat handed off (contract §7.2, "A long chat at `start`").
    if let Some(id) = crate::handoff::command_id(arguments) {
        return format!(
            "Call adlc_next with action start, `handoff` set to `{id}` and no request. adlc-next restores the owner's request and the summary from the earlier session."
        );
    }
    match arguments.trim() {
        "" => "Call adlc_next with action next to resume the run of this branch.".into(),
        "bug-report" => {
            "Load the adlc-next-report-issue skill and follow it. Do not start a run.".into()
        }
        _ => format!("{arguments}\n\nCall adlc_next with action start and the request above."),
    }
}

/// The words before the JSON of the fields that a hand-off carries to the next `start`.
const CARRIED_FIELDS: &str =
    "Pass these fields to that start too, exactly as this JSON gives them:";

/// Adds the `start` fields that a hand-off reply must carry to the next `start`, as one JSON
/// value at the end of the call line, which is the last line of the text. Each value stays
/// word for word. A text that does not end with the call line stays as it is.
pub(super) fn keep_start_fields(reply: &mut Value, fields: &[(&str, Option<Value>)]) {
    let kept: Map<String, Value> = fields
        .iter()
        .filter_map(|(name, value)| value.clone().map(|value| ((*name).to_owned(), value)))
        .collect();
    if kept.is_empty() {
        return;
    }
    let text = reply
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if text.ends_with(crate::worktree::START_CALL) {
        reply["text"] = json!(format!("{text} {CARRIED_FIELDS} {}", Value::Object(kept)));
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

/// The whole spent-nudges question when the holder's own record for the step
/// has expired (#569). Every line is short. `retry` and `stop` mean what they
/// mean in the usual text. ADLC never stops a child.
fn expired_spent_nudges_text(step: &str, role: &str) -> String {
    let details = format!(
        "The agent ended its turn at step `{step}` after {NUDGE_LIMIT} reminders without calling done.\n\nThe {role} for this step made no tool call for 10 minutes, but it may still be running.\n\nReply with one choice:\n\n- `retry`: give the agent {NUDGE_LIMIT} more reminders. The next packet can offer to dispatch that {role} again.\n- `stop`: end the run. ADLC does not stop a {role} that is still running."
    );
    crate::owner_message::OwnerNote::new("ADLC needs your decision about a silent agent.")
        .line("The agent stopped after three reminders without finishing.")
        .line("A helper may still be running.")
        .reply("retry")
        .detail(details)
        .finish("handover.nudge")
        .render()
}

/// The spent-nudges question at a review-like step, after
/// `REVIEW_TURN_LIMIT` more silent turn ends without progress.
fn review_turns_text(step: &str) -> String {
    let turns = NUDGE_LIMIT + REVIEW_TURN_LIMIT + 1;
    let details = format!(
        "The agent ended {turns} turns at step `{step}` without progress. A verifier may still be running.\n\nReply retry to give the agent {NUDGE_LIMIT} more reminders, or stop to end the run."
    );
    crate::owner_message::OwnerNote::new("ADLC needs your decision about a silent agent.")
        .line("The agent ended many turns without progress.")
        .line("A reviewer may still be running.")
        .reply("retry")
        .detail(details)
        .finish("handover.nudge")
        .render()
}

/// The spent-nudges question when the agent's last `done` at the step was refused. The
/// agent did call done, so the owner sees that refusal: when it was, whether the checkout
/// changed since, and its facts. The agent's next action stays out of it.
fn refused_spent_nudges_text(
    step: &str,
    refusal: &state::CountedRefusal,
    current: Option<&str>,
    now: u64,
) -> String {
    let facts = refusal.facts.clone().unwrap_or_default();
    let mut intro = format!(
        "The agent called done at step `{step}` and ADLC refused it. Then the agent ended its turn {NUDGE_LIMIT} times without another try."
    );
    if refusal.facts.is_some() {
        intro.push(' ');
        intro.push_str(&handover::since_text(&facts, current, now));
    }
    if let Some(clause) = handover::cause_clause(facts.cause.as_deref()) {
        intro.push_str(&format!(" The refusal says {clause}."));
    }
    handover::question(
        &intro,
        &refusal.message,
        &facts,
        &format!("give the agent {NUDGE_LIMIT} more reminders."),
    )
}

/// The spent-nudges question when the agent's last `done` at the step was refused before
/// ADLC counted a try, such as for uncommitted changes. The run log keeps that refusal and
/// its time.
fn early_refused_spent_nudges_text(step: &str, message: &str, at: u64, now: u64) -> String {
    handover::owner_text(
        &format!(
            "The agent called done at step `{step}`, and ADLC refused it before counting a try. That refusal is from {}. After {NUDGE_LIMIT} reminders, the step is still blocked.",
            handover::ago_text(at, now)
        ),
        message,
        "",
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
    /// The kind of the wake that this scheduled turn end answers.
    wake_kind: Option<String>,
    /// The session's wake before this turn end.
    prior_wake: Option<state::TurnWake>,
    identity: Option<(String, Option<u64>)>,
    scheduled: bool,
    request: Value,
    staged: bool,
    persisted: bool,
}

/// The reply key that marks a wake that counts as a turn end. It never reaches the adapter.
const WAKE_KIND: &str = "wakeKind";

fn wake_remaining(wake: &state::TurnWake, now: u64) -> u64 {
    wake.deadline.saturating_sub(now).min(wake.delay)
}

fn set_reply_wake(reply: &mut Value, wake: &state::TurnWake, now: u64) {
    reply["wakeAfterMs"] = json!(wake_remaining(wake, now));
    reply["wakeId"] = json!(wake.turn_id);
    reply["wakeGeneration"] = json!(wake.generation);
}

fn clear_reply_wake(reply: &mut Value) {
    if let Some(fields) = reply.as_object_mut() {
        fields.remove("wakeAfterMs");
        fields.remove("wakeId");
        fields.remove("wakeGeneration");
    }
}

fn push_queued_wakes(wake: &state::TurnWake, out: &mut Vec<state::TurnWake>) {
    let mut next = wake.queued.as_deref();
    while let Some(queued) = next {
        out.push(queued.clone());
        next = queued.queued.as_deref();
    }
}

fn take_turn_wakes(st: &mut RunState, session: &str) -> Vec<state::TurnWake> {
    let Some(mut wake) = st.turn_wakes.remove(session) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut next = wake.queued.take();
    out.push(wake);
    while let Some(mut queued) = next {
        let more = queued.queued.take();
        out.push(*queued);
        next = more;
    }
    out
}

fn make_wake_identities_unique(wakes: &mut [state::TurnWake], reserved: Option<(&str, u64)>) {
    let mut seen: Vec<(String, u64)> = Vec::new();
    if let Some((id, generation)) = reserved {
        seen.push((id.to_owned(), generation));
    }
    for wake in wakes {
        while seen
            .iter()
            .any(|(id, generation)| *id == wake.turn_id && *generation == wake.generation)
        {
            wake.generation = wake.generation.saturating_add(1);
        }
        seen.push((wake.turn_id.clone(), wake.generation));
    }
}

fn store_turn_wakes(st: &mut RunState, session: &str, mut wakes: Vec<state::TurnWake>) {
    wakes.sort_by_key(|wake| {
        (
            wake.deadline,
            u8::from(wake.kind.as_deref() != Some("leader-notice")),
        )
    });
    let mut queued: Option<Box<state::TurnWake>> = None;
    for mut wake in wakes.into_iter().rev() {
        wake.queued = queued;
        queued = Some(Box::new(wake));
    }
    if let Some(primary) = queued {
        st.turn_wakes.insert(session.to_owned(), *primary);
    } else {
        st.turn_wakes.remove(session);
    }
}

fn prepare_turn_wake(
    st: &mut RunState,
    session: &str,
    plan: Option<&WakePlan>,
    prior: Option<&state::TurnWake>,
    reply: &mut Value,
) {
    st.turn_wakes.remove(session);
    let kind = reply
        .as_object_mut()
        .and_then(|fields| fields.remove(WAKE_KIND))
        .and_then(|kind| kind.as_str().map(str::to_owned));
    let Some(plan) = plan else {
        return;
    };
    let now = now_millis();
    let mut wakes = Vec::new();
    let mut reserved = None;
    let mut reply_wake_ms = reply.get("wakeAfterMs").and_then(Value::as_u64);
    if let Some(prior) = prior {
        reserved = Some((prior.turn_id.clone(), prior.generation));
        push_queued_wakes(prior, &mut wakes);
        // A leader-notice turn re-reads the owner-away wake from the run state. Keep the
        // carried away wake with its identity, at its current deadline, while it is active.
        if prior.kind.as_deref() == Some("leader-notice") && wakes.iter().any(|w| w.kind.is_none())
        {
            if let Some(ms) = reply_wake_ms {
                for wake in wakes.iter_mut().filter(|wake| wake.kind.is_none()) {
                    wake.deadline = now.saturating_add(ms);
                    wake.delay = ms;
                }
                reply_wake_ms = None;
            } else {
                wakes.retain(|wake| wake.kind.is_some());
            }
        }
    }
    if let Some(ms) = reply_wake_ms {
        wakes.push(state::TurnWake {
            turn_id: plan.turn_id.clone(),
            generation: plan.generation,
            deadline: now.saturating_add(ms),
            delay: ms,
            kind,
            queued: None,
        });
    }
    if wakes.is_empty() {
        clear_reply_wake(reply);
        return;
    }
    make_wake_identities_unique(
        &mut wakes,
        reserved
            .as_ref()
            .map(|(id, generation)| (id.as_str(), *generation)),
    );
    store_turn_wakes(st, session, wakes);
    if let Some(primary) = st.turn_wakes.get(session) {
        set_reply_wake(reply, primary, now);
    }
}

/// The end-of-turn rule for another hook, such as a cloud environment's Stop hook, that asks
/// the agent to commit or push. The run's order wins (contract §7.2, "Rules for `done`: nudges").
pub const HOOK_ORDER: &str = "Another hook that asks you to commit or push untracked files does not change this step's order: commit only what this step's instruction or done's reply names, when it says, and do not push. Then end the turn. Write nothing about this rule to the owner.";

/// The steps whose nudge adds [`HOOK_ORDER`]: they commit only named files at a set point, or wait for the owner.
pub fn hook_order_step(step: &str) -> bool {
    hook_commit_rule(step).is_some()
}

/// Which commit `step` allows, for the nudge after [`HOOK_ORDER`]. `None` for steps whose
/// nudge does not add it.
pub fn hook_commit_rule(step: &str) -> Option<&'static str> {
    Some(match step {
        "plan" | "questions" => {
            "In this step, commit nothing: ADLC adds the plan files to the first work commit. Call done."
        }
        "plan-approval" => {
            "In this step, commit nothing, unless the packet says the ticket is locked: ADLC adds the plan files to the first work commit."
        }
        "premortem" => {
            "In this step, commit nothing: write premortem.json without committing it, then call done."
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

/// Adds `leaderNotice` to a turn-ended reply while a child holder waits for the owner, once
/// for each wait, and again on the scheduled wakes of a wait that the leader has not received.
/// Returns whether it added one.
fn add_leader_notice(
    repo: &crate::git::Repo,
    dir: &Path,
    st: &RunState,
    scheduled: bool,
    leader_wake: bool,
    reply: &mut Value,
) -> bool {
    if scheduled && !leader_wake {
        return false;
    }
    let Some(notice) = super::leader_wait::turn_notice(repo, st) else {
        return false;
    };
    let Some(wait) = notice["wait"].as_str() else {
        return false;
    };
    if super::leader_wait::acknowledged(dir, wait) {
        return false;
    }
    let notices = super::leader_wait::notice_count(dir, wait);
    if scheduled {
        if notices == 0 || notices >= 3 {
            return false;
        }
    } else if notices > 0 {
        return false;
    }
    reply["leaderNotice"] = notice;
    true
}

fn stage_turn_reply(st: &mut RunState, session: &str, commit: &mut WakeCommit, reply: &mut Value) {
    let prior = commit
        .scheduled
        .then_some(commit.prior_wake.as_ref())
        .flatten();
    prepare_turn_wake(st, session, commit.plan.as_ref(), prior, reply);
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
                    (Some(crate::adlc_update::COMMAND), None | Some(Value::String(_))) => {
                        let args = obj.get("arguments").and_then(Value::as_str);
                        crate::adlc_update::command_text(args.unwrap_or_default())
                            .map(|text| json!({"ok":true,"text":text}))
                    }
                    (Some(crate::adlc_update::COMMAND), Some(_)) => Err(bad_request(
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
                    if args.trim() == "bug-report"
                        || crate::handoff::command_id(args).is_some() =>
                {
                    Ok(json!({"ok":true,"text":command_text(args)}))
                }
                Some(Value::String(args)) => Ok(self.new_request_reply(args, session, announce)),
                _ => Err(bad_request(
                    "`arguments` must be text.",
                    "Pass the command's arguments as a string, or leave them out to resume.",
                )),
            }),
            "leader-notice" => Some(self.leader_notice(session, obj)),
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
            "tool-after" => Some(self.tool_after(session, obj)),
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
        // A separate request on a branch with an open run moves to its own worktree before the
        // usual routing, which would leave it to `start`'s `run-open` refusal.
        if mode.is_some()
            && let Some(repo) = &repo
            && let Some(reply) = self.open_run_command_reply(repo, session, args, announce)
        {
            return reply;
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
                let harness = crate::worktree::harness();
                let command = hand_off.open_command(args, harness);
                json!({
                    "ok":true,
                    "text":crate::worktree::hand_off_text(&hand_off, args, harness),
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
                let harness = crate::worktree::harness();
                let command = hand_off.open_command(args, harness);
                json!({
                    "ok":true,
                    "text":crate::worktree::pr_hand_off_text(&hand_off, args, harness),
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
                    "{}\n\nTell the owner: adlc-next could not prepare a worktree for this request ({why}), so it runs here.",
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

    /// `/adlc-next` with no argument starts a retroactive run when the
    /// branch has no run and qualifies. Otherwise it resumes.
    fn resume_text(&self) -> String {
        let existing = git::discover(&self.cwd).is_ok_and(|repo| {
            repo.branch
                .as_ref()
                .is_some_and(|branch| state::find_run(&repo.common_dir, branch).is_none())
                && crate::retroactive::local::gather(&repo).is_ok()
        });
        if existing {
            START_RETROACTIVE.into()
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
        if let Some(kept) = crate::restart::kept_findings(&repo, &run) {
            reply["keptFindings"] = kept;
        }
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
        crate::run_record::after_stop(&repo, &mut st);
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
        // Every report goes through the run's inbox, so a report never waits for the run lock
        // and a later `done` applies it before its check (contract §8, "Usage reports").
        // A folder that an archive moves refuses before anything is written into it.
        let lock = state::try_lock_unless_held(&dir)?;
        let received = now_millis();
        let offer = crate::dispatch_state::snapshot(&dir).map(|record| record.offer());
        let id = crate::run_usage::enqueue(
            &dir,
            &st.run,
            session,
            parent,
            offer,
            received,
            &Value::Object(obj.clone()),
        )?;
        // #613: a background dispatch reports its child at once. Bind it so the
        // holder's turn end, which can come before the child's first tool call,
        // does not drop the in-flight record. The dispatch record has its own lock.
        if let (Some(parent), Some(offer)) = (parent, offer)
            && obj.get("dispatch").is_some_and(Value::is_object)
        {
            let _ = crate::dispatch_state::record_child_of_offer(
                &dir, session, parent, offer, received,
            );
        }
        let pending = json!({"ok":true,"pending":true,"reportId":id});
        let Some(_lock) = lock else {
            return Ok(pending);
        };
        // A drain that fails keeps the report saved; `done` names the failure.
        match crate::run_usage::drain(&repo.common_dir, &dir, &st.run) {
            Ok(mut outcomes) => outcomes.remove(&id).unwrap_or(Ok(pending)),
            Err(_) => Ok(pending),
        }
    }

    /// The end of a tool call that `tool-before` named with `callId`. A planner or builder whose
    /// one call runs long stays running until the call ends (contract §7.2, "Running planners
    /// and builders"). It changes no run state and never waits for the run lock.
    fn tool_after(&self, session: &str, obj: &Map<String, Value>) -> Result<Value, Refusal> {
        let Some(call) = crate::dispatch_state::call_id(obj.get("callId").and_then(Value::as_str))
        else {
            return Err(bad_request(
                "`tool-after` needs a `callId` that is not blank and has at most 256 bytes.",
                "Pass the id of the tool call that ended, as `tool-before` named it.",
            ));
        };
        let Ok(repo) = git::discover(&self.cwd) else {
            return Ok(json!({"ok": true}));
        };
        // Only a subagent's call is tracked: the runs that govern it, as for `tool-before`.
        let parent = obj
            .get("parentSession")
            .and_then(Value::as_str)
            .filter(|parent| !parent.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| state::parent_of(&repo.common_dir, session));
        if let Some(parent) = parent {
            let runs = crate::lookup::StoreLookup::new(&repo, &self.table, session, Some(&parent));
            for run in runs.governing_runs() {
                let dir = state::run_dir(&repo.common_dir, &run.run);
                let _ = crate::dispatch_state::record_call_end(&dir, session, call);
            }
        }
        Ok(json!({"ok": true}))
    }

    /// The adapter reports whether one leader notice reached the leader chat. While the same
    /// wait is open and the leader has not called `status`, the reply arms the holder's wake for
    /// the next notice, up to three notices per wait.
    fn leader_notice(&self, session: &str, obj: &Map<String, Value>) -> Result<Value, Refusal> {
        let wait = obj
            .get("wait")
            .and_then(Value::as_str)
            .filter(|wait| !wait.trim().is_empty())
            .ok_or_else(|| {
                bad_request(
                    "`wait` must be non-empty text.",
                    "Pass the wait key from `leaderNotice`, then repeat the report.",
                )
            })?
            .to_owned();
        let delivered = obj
            .get("delivered")
            .and_then(Value::as_bool)
            .ok_or_else(|| {
                bad_request(
                    "`delivered` must be true or false.",
                    "Report whether the wake reached the leader chat, then repeat the request.",
                )
            })?;
        let harness = obj.get("harness").and_then(Value::as_str);
        let silent = json!({"ok": true});
        let Ok(repo) = git::discover(&self.cwd) else {
            return Ok(silent);
        };
        let Some(st) = state::find_open_run_of(&repo.common_dir, session) else {
            return Ok(silent);
        };
        if st.session != session {
            return Ok(silent);
        }
        let dir = state::run_dir(&repo.common_dir, &st.run);
        // A busy lock belongs to a short operation on the run. Wait for it so the delivery
        // report is logged and the resend wake is armed instead of lost.
        let _lock = match state::lock(&dir) {
            Ok(lock) => lock,
            Err(_) if !dir.exists() => return Ok(silent),
            Err(error) => return Err(error),
        };
        let Ok(mut current) = state::load(&repo.common_dir, &st.run) else {
            return Ok(silent);
        };
        if current.session != session {
            return Ok(silent);
        }
        super::leader_wait::log_delivery(&dir, session, &wait, delivered, harness);
        let mut reply = silent;
        let same_wait = super::leader_wait::turn_notice(&repo, &current)
            .and_then(|notice| notice["wait"].as_str().map(|value| value == wait))
            .unwrap_or(false);
        if same_wait && !super::leader_wait::acknowledged(&dir, &wait) {
            let notices = super::leader_wait::notice_count(&dir, &wait);
            if notices < 3 {
                let delay = 60_000;
                let now = now_millis();
                let mut wakes = take_turn_wakes(&mut current, session);
                // Replace an earlier leader resend wake with this report's wake, while any
                // wake of another kind keeps its own deadline and identity.
                wakes.retain(|wake| wake.kind.as_deref() != Some("leader-notice"));
                wakes.push(state::TurnWake {
                    turn_id: "leader-notice".into(),
                    generation: notices as u64,
                    deadline: now.saturating_add(delay),
                    delay,
                    kind: Some("leader-notice".into()),
                    queued: None,
                });
                make_wake_identities_unique(&mut wakes, None);
                store_turn_wakes(&mut current, session, wakes);
                if let Some(primary) = current.turn_wakes.get(session) {
                    set_reply_wake(&mut reply, primary, now);
                }
            } else {
                super::leader_wait::log_exhausted(&dir, &wait, session);
            }
        }
        let request = Value::Object(obj.clone());
        persist(&dir, &current, &request, &reply, None)?;
        Ok(reply)
    }

    fn turn_ended(&self, session: &str, obj: &Map<String, Value>) -> Result<Value, Refusal> {
        let silent = json!({"ok":true,"nudge":null});
        let repo = match git::discover(&self.cwd) {
            Ok(repo) => repo,
            Err(_) => return Ok(silent),
        };
        let _owner_dir = crate::owner_message::set_common_dir(&repo.common_dir);
        crate::native_question::note_attended(&repo.common_dir, session, obj);
        // The parent that the harness names for this session, as `tool-before` takes it.
        let parent = obj
            .get("parentSession")
            .and_then(Value::as_str)
            .filter(|parent| !parent.trim().is_empty() && *parent != session);
        // A harness that runs subagents in the background ends the holder's turn right after
        // its dispatch call. Claude Code runs its subagents within the holder's turn. An older
        // adapter that names no harness keeps the rule of a holder turn end that clears.
        let background = obj
            .get("harness")
            .and_then(Value::as_str)
            .is_some_and(|harness| harness != crate::claude_code::HARNESS);
        // The harness aborted the session, or it failed (contract §8, "Turn ended and nudges").
        let aborted = obj.get("aborted").and_then(Value::as_bool) == Some(true);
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
                        let _ = crate::dispatch_state::record_turn_end_as(
                            &entry.path(),
                            session,
                            turn_id,
                            crate::dispatch_state::TurnEnd {
                                background,
                                common_dir: Some(&repo.common_dir),
                            },
                        );
                    }
                }
            }
        };
        // An aborted or failed session gets no reminder: the person or the harness stopped it.
        // Its end still ends a dispatch that it served.
        if aborted {
            record_dispatch_turn_end();
            return Ok(silent);
        }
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
        // `turn-ended` never waits behind a busy run. It names a running done only when
        // the marker's own liveness is proven. Only the Claude Code hook gets a wait nudge.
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
        // A busy lock with a `done-running.json` marker belongs to a `done` call (live or
        // uncertain). Never wait behind it. A busy lock on a run of another branch belongs to
        // a sibling worktree, so a non-Claude turn-ended also returns silent. Any other busy
        // lock belongs to a short operation (such as adoption): wait and reload state.
        let _lock = match taken {
            Some(lock) => lock,
            None if crate::done_running::has_active_marker(&dir) => {
                record_dispatch_turn_end();
                if claude_code
                    && st.session == session
                    && obj.get("stopHookActive").and_then(Value::as_bool) != Some(true)
                {
                    return Ok(
                        json!({"ok":true,"nudge":"A run operation is busy, but the check state is uncertain. Wait for its reply or completion. Do not start another done or dispatch work, and do not edit, commit, stash, revert or push changes. After it finishes, call status."}),
                    );
                }
                return Ok(silent);
            }
            None if !claude_code
                && matches!(
                    (repo.branch.as_deref(), st.branch.as_deref()),
                    (Some(here), Some(run)) if here != run
                ) =>
            {
                return Ok(silent);
            }
            None => match state::lock(&dir) {
                Ok(lock) => lock,
                Err(_) if !dir.exists() => return Ok(silent),
                Err(error) => return Err(error),
            },
        };
        // This call holds the run lock, so a `done` marker beside it is stale. Keep it for
        // status and next, and refuse an unreadable marker rather than treating it as absent.
        crate::done_running::clear_stale(&dir).map_err(|error| state_io(&dir, &error))?;
        crate::done_running::interrupted(&dir).map_err(|error| state_io(&dir, &error))?;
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
                        kind: None,
                        queued: None,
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
            wake_kind: prior_wake
                .as_ref()
                .filter(|_| scheduled)
                .and_then(|wake| wake.kind.clone()),
            prior_wake: prior_wake.clone(),
            plan,
            identity,
            scheduled,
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
            let prior = commit
                .scheduled
                .then_some(commit.prior_wake.as_ref())
                .flatten();
            prepare_turn_wake(&mut st, session, commit.plan.as_ref(), prior, reply);
            state::save_atomic(&dir, &st).map_err(|error| state_io(&dir, &error))?;
        }
        if let Ok(Value::Object(fields)) = &mut result {
            fields.remove(WAKE_KIND);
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
        // The step's nudge is for the main agent. A builder that ADLC told to return gets
        // none; the main agent takes the run back with `next`.
        if self.builder_handed_back(st, repo, dir, session) {
            return Ok(silent);
        }
        let settings = Self::open_personal_settings(st);
        let titled_open = |st: &RunState, reply| titled(st, reply, settings.as_ref());
        let personal = settings.as_ref().and_then(|value| value.as_ref().ok());
        let notifications = notifier::Transition::before(
            st,
            personal.is_some_and(|settings| settings.notify_waiting),
        );
        let scheduled = obj.get("wake").and_then(Value::as_bool) == Some(true);
        let leader_wake = scheduled && commit.wake_kind.as_deref() == Some("leader-notice");
        let now = now_millis();
        let log = crate::state::read_log_tail(dir).unwrap_or_default();
        // The owner has a decision open: a pending confirmation of this session or its parents,
        // a refusal that waits for the owner, or a `done` of this session that a cancel or stop
        // ended. The agent rightly waits, so its turn end spends no reminder for up to
        // `DECISION_HOLD_MS`. A wake at the end of the hold is the turn end that it held back:
        // the normal turn-end rules follow, whether the decision is still open or closed.
        let decision = [
            crate::confirm::open_in_tree(repo, session),
            handover::owner_refusal_open(&log),
            crate::done_running::cancelled_at(dir)
                .filter(|(owner, since)| {
                    owner == session && !handover::acted_since(&log, session, *since)
                })
                .map(|(_, since)| since),
        ]
        .into_iter()
        .flatten()
        .max();
        let decision_due =
            decision.is_some_and(|since| now.saturating_sub(since) >= DECISION_HOLD_MS);
        if let Some(since) = decision.filter(|_| !decision_due) {
            let mut reply = titled_open(st, silent);
            let hold = DECISION_HOLD_MS - now.saturating_sub(since) + 1_000;
            // An earlier wake that ADLC set, such as a dispatch expiry, stays armed.
            let armed = commit
                .prior_wake
                .as_ref()
                .filter(|wake| wake.kind.is_none() && wake.deadline > now && !scheduled)
                .map(|wake| wake.deadline - now);
            match armed {
                Some(ms) if ms < hold => reply["wakeAfterMs"] = json!(ms),
                _ => {
                    reply["wakeAfterMs"] = json!(hold);
                    reply[WAKE_KIND] = json!("decision");
                }
            }
            return Ok(reply);
        }
        // A quick repeat waits for a wake that the adapter tracks by turn identity. Claude Code
        // sets no wakes, and an older adapter sends no `turnId` or no `harness`: they keep the
        // plain rules.
        let spaced_wakes = obj
            .get("turnId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.trim().is_empty())
            && obj
                .get("harness")
                .and_then(Value::as_str)
                .is_some_and(|harness| harness != crate::claude_code::HARNESS);
        let since_nudge = spaced_wakes
            .then(|| handover::since_last_nudge(&log, session, now))
            .flatten();
        // A refusal that blocked the agent, or a core call that missed its reply limit, spends
        // no reminder.
        let blocked = handover::blocked_since_last_nudge(&log, session);
        // A wake that ADLC set for the end of the spacing or of a decision hold is the turn
        // end that it held back. Other wakes keep their own rules.
        let wake_turn_end = scheduled
            && matches!(
                commit.wake_kind.as_deref(),
                Some("spacing" | "decision" | "leader-notice")
            );
        let mut taken = Vec::new();
        let away = (|| {
            let Some(_) = self.away_wake(st, repo)? else {
                return Ok(None);
            };
            self.table.check_binding(dir)?;
            crate::signals::check_retroactive(&repo.top, dir, st)?;
            taken = match self.take_away_answers(st, repo, &[]) {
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
                    let (id, _) = Self::open_handover_with(
                        st,
                        step.id,
                        text,
                        Self::retry_stop(),
                        crate::state::Need::OwnerFix,
                        None,
                        self.on_failure_setting(repo, st),
                    );
                    let mut reply = titled_open(
                        st,
                        json!({"ok":true,"nudge":format!("Call adlc_next with action next to see the owner question `{id}`.")}),
                    );
                    add_leader_notice(repo, dir, st, scheduled, leader_wake, &mut reply);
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
                add_leader_notice(repo, dir, st, scheduled, leader_wake, &mut reply);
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
            add_leader_notice(repo, dir, st, scheduled, leader_wake, &mut reply);
            stage_turn_reply(st, session, commit, &mut reply);
            notifications.persist(repo, dir, st, &Value::Object(obj.clone()), &mut reply, None)?;
            finish_turn_reply(dir, st, session, commit)?;
            return Ok(reply);
        }
        // #613, #569: classify the dispatch record once, from one snapshot and
        // one clock reading, so a record is never both running and expired. A
        // scheduled wake after the holder's record expired takes the normal
        // unscheduled path, so the holder hears about the step again.
        let record = crate::dispatch_state::snapshot(dir);
        let phase = record
            .as_ref()
            .and_then(|record| record.phase(st.open, now));
        let held = record.as_ref().filter(|record| record.held_by(session));
        let expired_child =
            scheduled && held.is_some() && phase == Some(crate::dispatch_state::Phase::Expired);
        // A judge handed back by a builder can run while the builder's record still exists.
        let wait = match self.open_step(st, repo).map(|step| step.id) {
            Some(id)
                if st.waiting_for == WaitingFor::Agent
                    && (record.is_none()
                        || (crate::related_handoff::pending(dir, id, st.open)
                            .unwrap_or(false)
                            && crate::dispatch_wait::has_role(dir, st.open, id, "judge"))) =>
            {
                crate::dispatch_wait::state(dir, &repo.top, session, st.open, id, now)
            }
            _ => crate::dispatch_wait::State::None,
        };
        // A wake past the wait limit is handled as an unscheduled turn end.
        let expired_wait = scheduled && wait == crate::dispatch_wait::State::Expired;
        if scheduled && !expired_child && !expired_wait && !wake_turn_end {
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
                add_leader_notice(repo, dir, st, scheduled, leader_wake, &mut reply);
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
                add_leader_notice(repo, dir, st, scheduled, leader_wake, &mut reply);
                stage_turn_reply(st, session, commit, &mut reply);
                persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
                finish_turn_reply(dir, st, session, commit)?;
                return Ok(reply);
            }
            let mut reply = titled_open(st, silent);
            if add_leader_notice(repo, dir, st, scheduled, leader_wake, &mut reply) {
                stage_turn_reply(st, session, commit, &mut reply);
                persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
                finish_turn_reply(dir, st, session, commit)?;
            }
            return Ok(reply);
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
        if let Some(flight) = record.as_ref().filter(|flight| {
            running
                && flight.dispatched_by(session)
                && flight.step == step.id
                && !matches!(&wait, crate::dispatch_wait::State::Outstanding { .. })
        }) {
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
        // A quick repeat after a reminder gets none. A wake at the end of the spacing handles
        // it as a turn end, so an agent that never acts still reaches the handover.
        if !scheduled && let Some(ms) = since_nudge.filter(|ms| *ms < NUDGE_SPACING_MS) {
            let mut reply = titled_open(st, silent);
            reply["wakeAfterMs"] = json!(NUDGE_SPACING_MS - ms + 1_000);
            reply[WAKE_KIND] = json!("spacing");
            if fingerprint_changed {
                stage_turn_reply(st, session, commit, &mut reply);
                persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
                finish_turn_reply(dir, st, session, commit)?;
            }
            return Ok(reply);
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
                    .clone()
                    .filter(|refusal| refusal.step == step.id);
                let current = adlc_packs::changes::checkout_fingerprint_in(&repo.top, Some(dir));
                let text = match (&expired_flight, &refused) {
                    _ if review => review_turns_text(step.id),
                    (Some(flight), _) => expired_spent_nudges_text(step.id, &flight.role),
                    (None, Some(refusal)) => {
                        refused_spent_nudges_text(step.id, refusal, current.as_deref(), now)
                    }
                    // A refusal before the try count saves no state; the log keeps it.
                    (None, None) => match handover::latest_done_refusal(dir, step.id) {
                        Some((message, _, at)) => {
                            early_refused_spent_nudges_text(step.id, &message, at, now)
                        }
                        None => {
                            let details = format!(
                                "The agent ended its turn at step `{}` after {NUDGE_LIMIT} reminders without calling done.\n\nReply retry to give the agent {NUDGE_LIMIT} more reminders, or stop to end the run.",
                                step.id
                            );
                            crate::owner_message::OwnerNote::new("ADLC needs your decision.")
                                .line(crate::owner_message::cause_line(None))
                                .line(crate::owner_message::safe_line())
                                .reply("retry")
                                .detail(details)
                                .finish("handover.nudge")
                                .render()
                        }
                    },
                };
                // After planning, spent reminders get a round, then an end (contract §7.2).
                // A review-like step, an eval run, a human gate policy and an expired
                // dispatch keep today's path.
                let flag_check = refused
                    .as_ref()
                    .and_then(|refusal| refusal.facts.as_ref())
                    .and_then(|facts| facts.cause.as_deref())
                    .is_some_and(handover::check_cause)
                    && self.on_failure_setting(repo, st)
                        == adlc_packs::config::OnFailureSetting::Flag;
                let path_rule = !review
                    && expired_flight.is_none()
                    && crate::owner_waits::after_planning(step.id)
                    && (flag_check
                        || !crate::human_gates::retries_handover(
                            repo,
                            st,
                            &format!("{HANDOVER_PREFIX}{}", step.id),
                        ));
                if path_rule {
                    let key = crate::stop_point::cause_key(step.id, Some("spent-reminders"));
                    let limits = crate::stop_point::limits(repo, st);
                    let cost = limits
                        .max_cost_usd
                        .and_then(|_| crate::stop_point::cost(repo, st));
                    let decision = crate::stop_point::decide(
                        None,
                        crate::stop_point::cause_rounds(st, &key),
                        crate::stop_point::run_rounds(st),
                        limits,
                        cost,
                    );
                    match decision {
                        crate::stop_point::Outcome::Round => {
                            crate::stop_point::take_round(st, &key);
                            st.nudges.remove(step.id);
                            let _ = state::append_log(
                                dir,
                                &json!({"ts":now_millis(),"event":"auto-retry","by":"core","step":step.id,"code":"not-ready","cause":"spent-reminders","tries":FLAIL_LIMIT,"path":crate::stop_point::StopPath::SpentReminders.as_str()}),
                            );
                            let nudge = match &refused {
                                Some(refusal) => format!(
                                    "The agent called done at step `{}` and ADLC refused it: {}\n{}\nADLC gave the agent {NUDGE_LIMIT} more reminders at step `{}`.",
                                    step.id, refusal.message, refusal.next, step.id
                                ),
                                None => match handover::latest_done_refusal(dir, step.id) {
                                    Some((message, next, _)) => format!(
                                        "The agent called done at step `{}` and ADLC refused it: {message}\n{next}\nADLC gave the agent {NUDGE_LIMIT} more reminders at step `{}`.",
                                        step.id, step.id
                                    ),
                                    None => format!(
                                        "The agent ended its turn at step `{}` without calling done. ADLC gave the agent {NUDGE_LIMIT} more reminders at step `{}`.",
                                        step.id, step.id
                                    ),
                                },
                            };
                            let mut reply = titled_open(st, json!({"ok":true,"nudge":nudge}));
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
                        crate::stop_point::Outcome::Limit(limit) => {
                            let cost_note =
                                crate::stop_point::unchecked_cost_sentence(limits, cost);
                            let message = refused
                                .as_ref()
                                .map(|refusal| refusal.message.clone())
                                .unwrap_or_else(|| {
                                    format!(
                                        "The agent stopped responding at step `{}` after {NUDGE_LIMIT} reminders without calling done.",
                                        step.id
                                    )
                                });
                            let facts = refused
                                .as_ref()
                                .and_then(|refusal| refusal.facts.clone())
                                .unwrap_or_default();
                            let why = format!(
                                "The agent stopped responding at step `{}` after {NUDGE_LIMIT} reminders.",
                                step.id
                            );
                            if let Some(refusal) = refused.as_ref()
                                && facts.cause.as_deref().is_some_and(handover::check_cause)
                                && self.flag_settlement(
                                    repo,
                                    st,
                                    step.id,
                                    facts.cause.as_deref(),
                                    true,
                                ) == handover::Settlement::ContinueFlagged
                                && self.can_continue_step(repo, st, step.id)
                            {
                                st.counted_refusal = Some(refusal.clone());
                                let flag_why = format!(
                                    "{why} {}",
                                    Self::flag_why(step.id, facts.cause.as_deref(), &facts)
                                );
                                if let Some(next) = self.flag_and_continue(
                                    st,
                                    repo,
                                    step.id,
                                    Some(limit),
                                    &flag_why,
                                    None,
                                    None,
                                ) {
                                    let mut reply =
                                        titled_open(st, json!({"ok":true,"nudge":next}));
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
                            if step.id == "build"
                                && refused.is_some()
                                && let Some(next) = self.go_on_at_build(st, repo, Some(limit), &why)
                            {
                                let mut reply = titled_open(st, json!({"ok":true,"nudge":next}));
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
                            let intro = format!("{why} ADLC ended the run and asks you nothing.");
                            let next = match crate::unresolved::end(
                                repo,
                                st,
                                step.id,
                                "not-ready",
                                &message,
                                &facts,
                                &crate::stop_point::Ending {
                                    limit: Some(limit),
                                    cost_note,
                                    intro: Some(intro),
                                },
                            ) {
                                Ok(report) => Self::unresolved_next(st, &report),
                                Err(error) => format!(
                                    "Cannot record the end of the run in the run log: {error}."
                                ),
                            };
                            let mut reply = titled_open(st, json!({"ok":true,"nudge":next}));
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
                        crate::stop_point::Outcome::Ask(_) => {}
                    }
                }
                let handover_cause = refused
                    .as_ref()
                    .and_then(|refusal| refusal.facts.as_ref())
                    .and_then(|facts| facts.cause.clone());
                let (id, _) = Self::open_handover_with(
                    st,
                    step.id,
                    text,
                    Self::retry_stop(),
                    crate::state::Need::Decision,
                    handover_cause.as_deref(),
                    self.on_failure_setting(repo, st),
                );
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
            if waits && !blocked {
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
        if !blocked {
            *count += 1;
        }
        let later = *count > 1;
        if signed_approval {
            // The step's instruction would ask for the approval again. `next` closes it
            // (contract §7.1, "Plan approval in the chat").
            let mut reply = titled_open(st, json!({"ok":true,"nudge":SIGNED_APPROVAL_NUDGE}));
            stage_turn_reply(st, session, commit, &mut reply);
            persist(dir, st, &Value::Object(obj.clone()), &reply, None)?;
            finish_turn_reply(dir, st, session, commit)?;
            return Ok(reply);
        }
        let mut instruction = if crate::related_handoff::pending(dir, step.id, st.open)
            .unwrap_or(false)
        {
            "Related-test selection is pending. Call next and follow its selection instructions; do not dispatch a builder or ask the owner to classify tests.".into()
        } else {
            step.instruction_for(&st.run, st.folder())
        };
        if step.id == "plan-approval" {
            instruction = approval_text(repo, st, &instruction);
        }
        let run_top = (step.id == "pull-request" && !st.eval)
            .then(|| crate::git::run_checkout(&repo.top, st.branch.as_deref()));
        if step.id == "pull-request" && !st.eval {
            let top = run_top.as_deref().unwrap_or(&repo.top);
            instruction = crate::pull_request_step::instruction(
                dir,
                instruction,
                personal.is_some_and(|s| s.pull_request_draft),
                &crate::pull_request_step::evidence_records(top, st.folder()),
                &crate::build_steps::held_checks_in(top, dir, &st.run),
                crate::statements::has_continued_failed_step(top, &st.run),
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
        if later {
            nudge.push(' ');
            nudge.push_str(OWN_QUESTION);
            nudge.push(' ');
            nudge.push_str(NO_CHANGE);
        }
        if let Some(text) = hook_order_text(step.id) {
            nudge.push(' ');
            nudge.push_str(&text);
        }
        // A nudge that cannot write the guide still names the step; `next` refuses with the cause.
        if step.id == "pull-request"
            && !st.eval
            && let Some(settings) = personal
            && let Ok(tail) = crate::pull_request_step::tail(
                run_top.as_deref().unwrap_or(&repo.top),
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
    /// A planner that holds the run never gets a nudge: when it ends its turn, the main agent
    /// takes the run back with `next`, and calls `done` itself if the step did not pass.
    fn builder_handed_back(&self, st: &RunState, repo: &Repo, dir: &Path, session: &str) -> bool {
        if st.planner.as_deref() == Some(session) && st.root_session.as_deref() != Some(session) {
            return true;
        }
        if st.builder.as_deref() != Some(session) || st.root_session.as_deref() == Some(session) {
            return false;
        }
        if !st.questions.is_empty() || st.waiting_for != WaitingFor::Agent {
            return true;
        }
        let step = self.open_step(st, repo).map_or("", |step| step.id);
        if crate::related_handoff::pending(dir, step, st.open).unwrap_or(false)
            || crate::related_handoff::handed_back(dir, step, st.open).is_some()
        {
            return true;
        }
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
        engine.handle(&request)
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

    fn append_fixture_pass(top: &Path, run: &str, step: &str) {
        let digest = adlc_evidence::subject(top, "HEAD", None).unwrap();
        let statement = adlc_evidence::Statement {
            _type: adlc_evidence::STATEMENT_TYPE.into(),
            predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
            subject: vec![adlc_evidence::Subject {
                name: "change".into(),
                digest,
            }],
            predicate: adlc_evidence::Predicate {
                ticket: run.into(),
                step: step.into(),
                eval: false,
                result: adlc_evidence::StepResult::Pass,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: adlc_evidence::Tool {
                    version: "fixture".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: adlc_evidence::timestamp(),
            },
        };
        adlc_evidence::append_local(top, run, statement, &adlc_evidence::Signer::Unsigned).unwrap();
    }

    #[cfg(unix)]
    fn evidence_crash_check(ctx: &crate::steps::CheckCtx) -> crate::steps::Outcome {
        if ctx.on_done {
            let attempts = ctx.state_dir.join("evidence-check-attempts");
            let count = std::fs::read_to_string(&attempts)
                .ok()
                .and_then(|n| n.parse::<u32>().ok())
                .unwrap_or(0);
            std::fs::write(&attempts, (count + 1).to_string()).unwrap();
            if std::env::var_os("ADLC_TEST_INTERRUPTED_EVIDENCE_TOP").is_none() {
                return crate::steps::Outcome::NotReady {
                    message: "The interrupted check ran again.".into(),
                    next: "Inspect the recorded pass.".into(),
                };
            }
            let digest = adlc_evidence::subject(ctx.top, "HEAD", None).unwrap();
            let statement = adlc_evidence::Statement {
                _type: adlc_evidence::STATEMENT_TYPE.into(),
                predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
                subject: vec![adlc_evidence::Subject {
                    name: "change".into(),
                    digest,
                }],
                predicate: adlc_evidence::Predicate {
                    ticket: ctx.run.into(),
                    step: std::env::var("ADLC_TEST_INTERRUPTED_EVIDENCE_STEP")
                        .unwrap_or_else(|_| "stub-one".into()),
                    eval: false,
                    result: adlc_evidence::StepResult::Pass,
                    signals: vec![],
                    reviewers: vec![],
                    missing_capabilities: vec![],
                    evidence: vec![],
                    tool: adlc_evidence::Tool {
                        version: "fixture".into(),
                        policy: None,
                        build: None,
                    },
                    previous: None,
                    time: adlc_evidence::timestamp(),
                },
            };
            adlc_evidence::append_local(
                ctx.top,
                ctx.run,
                statement,
                &adlc_evidence::Signer::Unsigned,
            )
            .unwrap();
            std::fs::write(ctx.state_dir.join("evidence-check-ready"), "ready").unwrap();
            loop {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        crate::steps::Outcome::NotReady {
            message: "Pending".into(),
            next: "Retry".into(),
        }
    }

    #[cfg(unix)]
    fn evidence_crash_table() -> crate::steps::StepTable {
        crate::steps::StepTable::new(vec![crate::steps::Step {
            id: "stub-one",
            instruction: "Run the check.",
            may_write: &[],
            why: "Synthetic check",
            check: evidence_crash_check,
            dispatch: None,
        }])
        .unwrap()
    }

    /// A real done writes its marker under the run lock. An incomplete drop leaves the
    /// marker and releases its liveness lock, as process death does.
    fn abandon_marker(dir: &Path, step: Option<&str>, tip: Option<&str>) {
        let _lock = state::lock(dir).unwrap();
        drop(crate::done_running::Marker::begin_call_with_tip(
            dir, "s-1", step, None, None, tip,
        ));
    }

    fn abandon_marker_at(dir: &Path, step: &str, position: usize, tip: Option<&str>) {
        let _lock = state::lock(dir).unwrap();
        drop(crate::done_running::Marker::begin_call_with_tip(
            dir,
            "s-1",
            Some(step),
            None,
            Some(position),
            tip,
        ));
    }

    fn race_prelock(engine: &Engine, dir: &Path, op: &'static str) -> Value {
        std::thread::scope(|scope| {
            let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
            let (resume_tx, resume_rx) = std::sync::mpsc::channel();
            let (reply_tx, reply_rx) = std::sync::mpsc::channel();
            scope.spawn(move || {
                crate::engine::dispatch::before_view_prelock(move || {
                    arrived_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                });
                reply_tx
                    .send(ask(engine, json!({"op":op,"session":"s-1"})))
                    .unwrap();
            });
            arrived_rx.recv_timeout(Duration::from_secs(20)).unwrap();
            let lock = state::lock(dir).unwrap();
            let mut marker = crate::done_running::Marker::begin(dir, "s-1", Some("stub-one"));
            resume_tx.send(()).unwrap();
            let reply = reply_rx
                .recv_timeout(Duration::from_secs(20))
                .expect("view waited behind done");
            marker.complete();
            drop(marker);
            drop(lock);
            reply
        })
    }

    fn race_decision_lock(engine: &Engine, dir: &Path, op: &'static str) -> Value {
        std::thread::scope(|scope| {
            let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
            let (resume_tx, resume_rx) = std::sync::mpsc::channel();
            let (reply_tx, reply_rx) = std::sync::mpsc::channel();
            scope.spawn(move || {
                crate::remote_decision::before_view_decision_lock(move || {
                    arrived_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                });
                reply_tx
                    .send(ask(engine, json!({"op":op,"session":"s-1"})))
                    .unwrap();
            });
            arrived_rx.recv_timeout(Duration::from_secs(20)).unwrap();
            let lock = state::lock(dir).unwrap();
            let mut marker = crate::done_running::Marker::begin(dir, "s-1", Some("stub-one"));
            resume_tx.send(()).unwrap();
            let reply = reply_rx
                .recv_timeout(Duration::from_secs(20))
                .expect("view waited behind done");
            marker.complete();
            drop(marker);
            drop(lock);
            reply
        })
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
        let mut marker = crate::done_running::Marker::begin(&dir, "s-1", Some("stub-one"));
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
        // done returns after persistence: the marker goes before the lock.
        marker.complete();
        drop(marker);
        drop(lock);
        assert_eq!(nudges(&dir, &run), (0, 0));
        for count in 1..=NUDGE_LIMIT {
            let reply = ask(&engine, claude_stop(false));
            let nudge = reply["nudge"].as_str().expect("a step nudge");
            assert!(nudge.starts_with("The open step is `stub-one`."), "{nudge}");
            assert_eq!(nudges(&dir, &run), (count, 0));
        }
        // After planning, spent reminders give a round that states the refusal again; no
        // owner question opens.
        let reply = ask(&engine, claude_stop(false));
        assert!(
            reply["nudge"]
                .as_str()
                .is_some_and(|nudge| nudge.contains("ADLC gave the agent 3 more reminders")),
            "{reply}"
        );
        let st = state::load(&git::discover(&engine.cwd).unwrap().common_dir, &run).unwrap();
        assert!(st.questions.is_empty(), "{:?}", st.questions);
        for name in ["stale", "legacy", "malformed", "missing"] {
            let (_top, engine, dir, run) = started(name);
            if name == "stale" {
                abandon_marker(&dir, Some("stub-one"), None);
            } else if name == "legacy" {
                std::fs::write(
                    dir.join("done-running.json"),
                    json!({
                        "session":"s-1", "step":"stub-one", "pid":std::process::id(), "startedAt":1,
                    })
                    .to_string(),
                )
                .unwrap();
            } else if name == "malformed" {
                std::fs::write(dir.join("done-running.json"), "{").unwrap();
            }
            let before_state = std::fs::read(dir.join("state.json")).unwrap();
            let before_log = std::fs::read(dir.join("log.jsonl")).unwrap();
            let before_marker = std::fs::read(dir.join("done-running.json")).ok();
            let other = state::lock(&dir).unwrap();
            let ops: &[&str] = if name == "missing" {
                &["status-snapshot", "next-snapshot"]
            } else {
                &["status", "status-snapshot", "next", "next-snapshot"]
            };
            for &op in ops {
                let reply = ask(&engine, json!({"op":op,"session":"s-1"}));
                assert_eq!(reply["ok"], true, "{name} {op}: {reply}");
                assert!(reply.get("runningCheck").is_none(), "{name} {op}: {reply}");
                assert!(reply["dispatch"].is_null(), "{name} {op}: {reply}");
                assert!(
                    !reply["instruction"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("A done call is running"),
                    "{name} {op}: {reply}"
                );
            }
            if name != "missing" {
                let reply = ask(&engine, claude_stop(false));
                let nudge = reply["nudge"].as_str().unwrap();
                assert!(nudge.contains("uncertain"), "{name}: {reply}");
                assert!(!nudge.contains("is still running"), "{name}: {reply}");
                let silent = ask(&engine, json!({"op":"turn-ended","session":"s-1"}));
                assert!(silent["nudge"].is_null(), "{name}: {silent}");
            }
            assert_eq!(nudges(&dir, &run), (0, 0), "{name}");
            assert_eq!(
                std::fs::read(dir.join("state.json")).unwrap(),
                before_state,
                "{name}"
            );
            assert_eq!(
                std::fs::read(dir.join("log.jsonl")).unwrap(),
                before_log,
                "{name}"
            );
            assert_eq!(
                std::fs::read(dir.join("done-running.json")).ok(),
                before_marker,
                "{name}"
            );
            drop(other);
        }
    }

    /// A mutation check applied a mutant: the turn end names the file as ADLC's mutant and
    /// asks for no commit of it. Without a mutant, the text has no such note.
    #[test]
    fn a_turn_end_during_a_mutant_says_the_core_restores_it() {
        let (_top, engine, dir, run) = started("done-running-mutant");
        let lock = state::lock(&dir).unwrap();
        let before_state = std::fs::read(dir.join("state.json")).unwrap();
        let before_log = std::fs::read(dir.join("log.jsonl")).unwrap();
        for op in ["next-snapshot", "status-snapshot"] {
            let reply = ask(&engine, json!({"op":op,"session":"s-2"}));
            assert_eq!(reply["ok"], true, "{reply}");
            assert!(reply.get("runningCheck").is_none(), "{reply}");
            assert!(reply.get("dispatch").is_none(), "{reply}");
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
            assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
        }
        std::fs::create_dir_all(dir.join("mutation")).unwrap();
        std::fs::write(
            dir.join("mutation/restore.json"),
            json!({"file":"src/stats.rs","originalSha256":"0","mutantSha256":"1"}).to_string(),
        )
        .unwrap();
        let snapshot = ask(&engine, json!({"op":"status-snapshot","session":"s-1"}));
        assert!(snapshot.get("runningCheck").is_none(), "{snapshot}");
        assert_eq!(
            snapshot["uncertainMutant"]["file"], "src/stats.rs",
            "{snapshot}"
        );
        let mut marker = crate::done_running::Marker::begin(&dir, "s-1", Some("mutation"));
        let reply = ask(&engine, claude_stop(false));
        let nudge = reply["nudge"].as_str().expect("a wait nudge");
        assert!(
            nudge.contains(
                "The uncommitted change in `src/stats.rs` is ADLC's own mutant, and the running done call restores it. Do not commit, stash, revert or push it"
            ),
            "{nudge}"
        );
        assert!(!nudge.contains(HOOK_ORDER), "{nudge}");
        let group = dir.join(adlc_packs::command::GROUPS_DIR).join("stale.json");
        std::fs::create_dir_all(group.parent().unwrap()).unwrap();
        std::fs::write(&group, "{}").unwrap();
        let before_state = std::fs::read(dir.join("state.json")).unwrap();
        let before_log = std::fs::read(dir.join("log.jsonl")).unwrap();
        let before_journal = std::fs::read(dir.join("mutation/restore.json")).unwrap();
        for (op, session) in [("next", "s-1"), ("next", "s-2"), ("next-snapshot", "s-2")] {
            let reply = ask(&engine, json!({"op":op,"session":session}));
            assert_eq!(reply["ok"], true, "{op} {session}: {reply}");
            assert_eq!(reply["run"], run, "{reply}");
            assert_eq!(reply["runningCheck"]["step"], "mutation", "{reply}");
            assert!(reply.get("dispatch").is_none(), "{reply}");
            assert!(reply.get("mutantLeftover").is_none(), "{reply}");
            let instruction = reply["instruction"].as_str().unwrap();
            assert!(instruction.contains("src/stats.rs"), "{reply}");
            assert!(instruction.contains("Do not start another done"), "{reply}");
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
            assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
            assert_eq!(std::fs::read(&group).unwrap().as_slice(), b"{}");
            assert_eq!(
                std::fs::read(dir.join("mutation/restore.json")).unwrap(),
                before_journal
            );
        }
        for op in ["status", "status-snapshot"] {
            let reply = ask(&engine, json!({"op":op,"session":"s-1"}));
            assert_eq!(reply["ok"], true, "{reply}");
            assert_eq!(reply["runningCheck"]["step"], "mutation", "{reply}");
            assert!(
                reply["instruction"]
                    .as_str()
                    .unwrap()
                    .contains("Do not start another done"),
                "{reply}"
            );
            assert_eq!(reply["liveMutant"]["file"], "src/stats.rs", "{reply}");
            assert!(reply.get("mutantLeftover").is_none(), "{reply}");
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
            assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
            assert_eq!(std::fs::read(&group).unwrap().as_slice(), b"{}");
            assert_eq!(
                std::fs::read(dir.join("mutation/restore.json")).unwrap(),
                before_journal
            );
        }
        let st = state::load_from_dir(&dir, &run).unwrap();
        let mut policy = crate::adoption::Policy::load(&dir).unwrap();
        policy.record(&st, "blocked").unwrap();
        policy.save(&dir).unwrap();
        for op in ["next", "next-snapshot", "status-snapshot"] {
            let reply = ask(&engine, json!({"op":op,"session":"blocked"}));
            assert_eq!(
                reply["refusal"]["code"], "resume-confirmation-required",
                "{reply}"
            );
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
            assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
        }
        // The mutant is restored: the note goes, and still nothing counts.
        std::fs::remove_file(dir.join("mutation/restore.json")).unwrap();
        let reply = ask(&engine, claude_stop(false));
        assert!(
            !reply["nudge"].as_str().unwrap().contains("mutant"),
            "{reply}"
        );
        marker.complete();
        drop(marker);
        drop(lock);
        assert_eq!(nudges(&dir, &run), (0, 0));

        // A normal packet at mutation can offer a reviewer. A journal left by an interrupted
        // check must prevent building that packet, not merely prepend a warning to it.
        fn pending(_: &crate::steps::CheckCtx) -> crate::steps::Outcome {
            crate::steps::Outcome::NotReady {
                message: "Pending".into(),
                next: "Retry".into(),
            }
        }
        fn reviewer(ctx: &crate::steps::CheckCtx) -> Option<crate::steps::Dispatch> {
            ctx.state_dir
                .join("offer-review")
                .exists()
                .then(|| crate::steps::Dispatch {
                    role: "reviewer.synthetic".into(),
                    model: None,
                    effort: None,
                    brief: "Review the change.",
                    input: None,
                })
        }
        let top = temp_repo("interrupted-mutant-review");
        let table = crate::steps::StepTable::new(vec![crate::steps::Step {
            id: "mutation",
            instruction: "Run the mutation check.",
            may_write: &[],
            why: "Synthetic check",
            check: pending,
            dispatch: Some(reviewer),
        }])
        .unwrap();
        let engine = Engine::new(top.to_path_buf(), table);
        let started = ask(
            &engine,
            json!({"op":"start","session":"s-1","request":"Add a note"}),
        );
        let run = started["run"].as_str().unwrap();
        let repo = git::discover(&top).unwrap();
        let dir = state::run_dir(&repo.common_dir, run);
        std::fs::write(dir.join("offer-review"), "").unwrap();
        let normal = ask(&engine, json!({"op":"next","session":"s-1"}));
        assert_eq!(normal["dispatch"]["role"], "reviewer.synthetic", "{normal}");
        let original = b"original\n";
        let mutant = b"mutant\n";
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::write(top.join("src/note.rs"), mutant).unwrap();
        std::fs::create_dir_all(dir.join("mutation")).unwrap();
        std::fs::write(dir.join("mutation/restore.bin"), original).unwrap();
        let digest = |bytes: &[u8]| {
            adlc_evidence::sha256(bytes)
                .trim_start_matches("sha256:")
                .to_owned()
        };
        std::fs::write(dir.join("mutation/restore.json"), json!({
            "file":"src/note.rs", "originalSha256":digest(original), "mutantSha256":digest(mutant),
        }).to_string()).unwrap();
        abandon_marker(&dir, Some("mutation"), None);
        let state_before = std::fs::read(dir.join("state.json")).unwrap();
        let log_before = std::fs::read(dir.join("log.jsonl")).unwrap();
        let snapshot = ask(&engine, json!({"op":"status-snapshot","session":"s-1"}));
        assert_eq!(snapshot["mutantLeftover"]["state"], "mutant", "{snapshot}");
        assert_eq!(
            snapshot["interruptedCheck"]["step"], "mutation",
            "{snapshot}"
        );
        assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), state_before);
        assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), log_before);
        let blocked = ask(&engine, json!({"op":"next","session":"s-1"}));
        assert_eq!(blocked["mutantLeftover"]["state"], "mutant", "{blocked}");
        assert_eq!(blocked["interruptedCheck"]["step"], "mutation", "{blocked}");
        assert!(blocked["dispatch"].is_null(), "{blocked}");
        assert!(blocked.get("dispatches").is_none(), "{blocked}");
        assert_eq!(blocked["mayWrite"], json!([]), "{blocked}");
        assert!(
            !blocked["instruction"]
                .as_str()
                .unwrap()
                .contains("Dispatch"),
            "{blocked}"
        );
        assert_eq!(std::fs::read(top.join("src/note.rs")).unwrap(), mutant);
    }

    /// A stale marker survives both harnesses' turn ends and read-only requests until a valid
    /// retry reaches its check. A refused retry does not acknowledge it.
    #[test]
    fn a_stale_marker_does_not_hold_back_a_reminder() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        for (name, request, status_first) in [
            ("claude", claude_stop(false), false),
            (
                "other",
                json!({"op":"turn-ended","session":"s-1","turnId":"event-a"}),
                true,
            ),
        ] {
            let (top, engine, dir, run) = started(name);
            abandon_marker(&dir, Some("stub-one"), None);
            let original = crate::done_running::interrupted(&dir).unwrap().unwrap();
            let before_state = std::fs::read(dir.join("state.json")).unwrap();
            let before_log = std::fs::read(dir.join("log.jsonl")).unwrap();
            let group = dir.join(adlc_packs::command::GROUPS_DIR).join("stale.json");
            std::fs::create_dir_all(group.parent().unwrap()).unwrap();
            std::fs::write(&group, "{}").unwrap();
            let marker_bytes = std::fs::read(dir.join("done-running.json")).unwrap();
            let lock_bytes = std::fs::read(dir.join("state.lock")).unwrap();
            let command = dir.join(adlc_packs::command::running::FILE);
            std::fs::write(&command, "{}").unwrap();
            let read_only = ask(&engine, json!({"op":"status-snapshot","session":"s-1"}));
            assert_eq!(
                read_only["interruptedCheck"]["step"], "stub-one",
                "{name}: {read_only}"
            );
            assert!(
                read_only.get("runningCheck").is_none(),
                "{name}: {read_only}"
            );
            assert_eq!(
                std::fs::read(dir.join("done-running.json")).unwrap(),
                marker_bytes
            );
            assert!(!dir.join("done-interrupted.json").exists());
            assert_eq!(std::fs::read(dir.join("state.lock")).unwrap(), lock_bytes);
            assert_eq!(std::fs::read(&group).unwrap(), b"{}");
            assert_eq!(std::fs::read(&command).unwrap(), b"{}");
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
            assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
            let snapshot = ask(&engine, json!({"op":"next-snapshot","session":"s-1"}));
            assert_eq!(snapshot["ok"], true, "{name}: {snapshot}");
            assert!(snapshot.get("runningCheck").is_none(), "{name}: {snapshot}");
            assert!(snapshot.get("dispatch").is_none(), "{name}: {snapshot}");
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
            assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
            assert!(dir.join("done-running.json").exists());

            // A new engine reads the same run, as after a restart.
            let engine = Engine::new(top.to_path_buf(), crate::steps::stubs());
            if status_first {
                let reply = ask(&engine, json!({"op":"status","session":"s-1"}));
                assert_eq!(
                    reply["interruptedCheck"]["step"], "stub-one",
                    "{name}: {reply}"
                );
            }
            let reply = ask(&engine, request);
            let nudge = reply["nudge"].as_str().expect("a step nudge");
            assert!(
                nudge.starts_with("The open step is `stub-one`."),
                "{name}: {nudge}"
            );
            assert_eq!(crate::done_running::running_step(&dir), None, "{name}");
            assert_eq!(nudges(&dir, &run), (1, 0), "{name}");
            let saved_marker = std::fs::read(dir.join("done-interrupted.json")).unwrap();
            let saved_state = std::fs::read(dir.join("state.json")).unwrap();
            let saved_log = std::fs::read(dir.join("log.jsonl")).unwrap();
            let snapshot = ask(&engine, json!({"op":"status-snapshot","session":"s-1"}));
            assert_eq!(
                snapshot["interruptedCheck"]["step"], "stub-one",
                "{name}: {snapshot}"
            );
            assert_eq!(
                std::fs::read(dir.join("done-interrupted.json")).unwrap(),
                saved_marker
            );
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), saved_state);
            assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), saved_log);

            for op in ["status", "next", "status", "next"] {
                let reply = ask(&engine, json!({"op":op,"session":"s-1"}));
                assert_eq!(reply["ok"], true, "{name}: {reply}");
                assert_eq!(
                    reply["interruptedCheck"]["step"], "stub-one",
                    "{name}: {reply}"
                );
                assert_eq!(
                    reply["interruptedCheck"]["since"], original["startedAt"],
                    "{name}"
                );
                assert_eq!(reply["interruptedCheck"]["pid"], original["pid"], "{name}");
                assert!(reply.get("runningCheck").is_none(), "{name}: {reply}");
                assert!(reply["dispatch"].is_null(), "{name}: {reply}");
                let instruction = reply["interruptedCheck"]["instruction"].as_str().unwrap();
                assert!(instruction.contains("uncertain"), "{name}: {reply}");
                assert!(
                    instruction.contains("may already be recorded"),
                    "{name}: {reply}"
                );
            }
            // A saved owner question remains reachable even when done cannot run yet.
            let original_state = state::load_from_dir(&dir, &run).unwrap();
            let mut waiting = original_state.clone();
            waiting.waiting_for = WaitingFor::Owner;
            waiting.questions.push(state::Question {
                id: "handover-stub-one".into(),
                text: "Choose how to proceed.".into(),
                options: vec!["retry".into(), "stop".into()],
                ..Default::default()
            });
            state::save_atomic(&dir, &waiting).unwrap();
            let waiting_packet = ask(&engine, json!({"op":"next","session":"s-1"}));
            assert_eq!(
                waiting_packet["interruptedCheck"]["step"], "stub-one",
                "{name}: {waiting_packet}"
            );
            assert_eq!(
                waiting_packet["questions"][0]["id"], "handover-stub-one",
                "{name}: {waiting_packet}"
            );
            state::save_atomic(&dir, &original_state).unwrap();

            for step in [json!(1), json!("stub-two")] {
                let reply = ask(&engine, json!({"op":"done","session":"s-1","step":step}));
                assert_eq!(reply["ok"], false, "{name}: {reply}");
                assert_eq!(
                    crate::done_running::interrupted(&dir).unwrap(),
                    Some(original.clone()),
                    "{name}"
                );
            }
            // A syntactically valid done which reaches its check acknowledges the marker.
            let notes = top
                .join(".adlc/changes")
                .join(state::folder_in_dir(&dir, &run));
            std::fs::create_dir_all(&notes).unwrap();
            std::fs::write(notes.join("stub-one.md"), "done\n").unwrap();
            let reply = ask(
                &engine,
                json!({"op":"done","session":"s-1","step":"stub-one"}),
            );
            assert_eq!(reply["step"], "stub-two", "{name}: {reply}");
            assert!(
                crate::done_running::interrupted(&dir).unwrap().is_none(),
                "{name}"
            );
            let reply = ask(&engine, json!({"op":"status","session":"s-1"}));
            assert!(reply.get("interruptedCheck").is_none(), "{name}: {reply}");

            // The previous check may have saved its result just before the process died.
            abandon_marker(&dir, Some("stub-one"), None);
            let next = ask(&engine, json!({"op":"next","session":"s-1"}));
            assert_eq!(next["step"], "stub-two", "{name}: {next}");
            assert_eq!(
                next["interruptedCheck"]["step"], "stub-one",
                "{name}: {next}"
            );
            // Even if the next step is already ready, a step-less retry must not run it.
            std::fs::write(notes.join("stub-two.md"), "done\n").unwrap();
            let retry = ask(&engine, json!({"op":"done","session":"s-1"}));
            assert_eq!(retry["step"], "stub-two", "{name}: {retry}");
            assert_eq!(state::load_from_dir(&dir, &run).unwrap().open, 1, "{name}");
            assert!(
                crate::done_running::interrupted(&dir).unwrap().is_none(),
                "{name}"
            );
            abandon_marker(&dir, Some("stub-one"), None);
            let previous = ask(
                &engine,
                json!({"op":"done","session":"s-1","step":"stub-one"}),
            );
            assert_eq!(previous["ok"], true, "{name}: {previous}");
            assert!(
                crate::done_running::interrupted(&dir).unwrap().is_none(),
                "{name}"
            );
            abandon_marker(&dir, Some("stub-one"), None);
            let named_current = ask(
                &engine,
                json!({"op":"done","session":"s-1","step":"stub-two"}),
            );
            assert_eq!(named_current["step"], "stub-two", "{name}: {named_current}");
            assert_eq!(state::load_from_dir(&dir, &run).unwrap().open, 1, "{name}");
            assert!(
                crate::done_running::interrupted(&dir).unwrap().is_none(),
                "{name}"
            );
        }
        for (name, step) in [
            ("missing-step", None),
            ("unknown-step", Some("not-a-step")),
            ("future-step", Some("stub-two")),
        ] {
            let (_top, engine, dir, run) = started(name);
            abandon_marker(&dir, step, None);
            for request in [
                json!({"op":"done","session":"s-1"}),
                json!({"op":"done","session":"s-1","step":"stub-one"}),
            ] {
                let reply = ask(&engine, request);
                assert_eq!(
                    reply["refusal"]["code"], "interrupted-check",
                    "{name}: {reply}"
                );
                assert_eq!(state::load_from_dir(&dir, &run).unwrap().open, 0, "{name}");
                assert!(
                    crate::done_running::interrupted(&dir).unwrap().is_some(),
                    "{name}"
                );
            }
        }
        // Feedback can schedule build more than once. The saved position, not the first
        // matching name, decides whether the interrupted attempt already advanced.
        fn repeated_check(ctx: &crate::steps::CheckCtx) -> crate::steps::Outcome {
            if ctx.on_done {
                std::fs::write(ctx.state_dir.join("repeated-check-ran"), "ran").unwrap();
            }
            crate::steps::Outcome::NotReady {
                message: "Pending".into(),
                next: "Retry".into(),
            }
        }
        for (name, position, named, tip, expected) in [
            ("earlier-unnamed", Some(0), false, None, None),
            ("earlier-named", Some(0), true, None, None),
            (
                "current-tip-unnamed",
                Some(2),
                false,
                Some("chain"),
                Some("not-ready"),
            ),
            (
                "current-tip-named",
                Some(2),
                true,
                Some("chain"),
                Some("not-ready"),
            ),
            (
                "current-without-tip-unnamed",
                Some(2),
                false,
                None,
                Some("interrupted-evidence"),
            ),
            (
                "current-without-tip-named",
                Some(2),
                true,
                None,
                Some("interrupted-evidence"),
            ),
            (
                "current-missing-tip-unnamed",
                Some(2),
                false,
                Some("missing"),
                Some("interrupted-evidence"),
            ),
            (
                "current-missing-tip-named",
                Some(2),
                true,
                Some("missing"),
                Some("interrupted-evidence"),
            ),
            (
                "legacy-unnamed",
                None,
                false,
                None,
                Some("interrupted-check"),
            ),
            ("legacy-named", None, true, None, Some("interrupted-check")),
            (
                "mismatched-index",
                Some(1),
                false,
                None,
                Some("interrupted-check"),
            ),
            (
                "out-of-range-index",
                Some(3),
                true,
                None,
                Some("interrupted-check"),
            ),
        ] {
            let top = temp_repo(name);
            crate::testutil::git(
                &top,
                &[
                    "commit",
                    "--allow-empty",
                    "--no-gpg-sign",
                    "-m",
                    "Synthetic base",
                ],
            )
            .unwrap();
            let table = crate::steps::StepTable::new(vec![
                crate::steps::Step {
                    id: "build",
                    instruction: "Build.",
                    may_write: &[],
                    why: "Synthetic",
                    check: repeated_check,
                    dispatch: None,
                },
                crate::steps::Step {
                    id: "review",
                    instruction: "Review.",
                    may_write: &[],
                    why: "Synthetic",
                    check: repeated_check,
                    dispatch: None,
                },
            ])
            .unwrap();
            let engine = Engine::new(top.to_path_buf(), table);
            let started = ask(
                &engine,
                json!({"op":"start","session":"s-1","request":"Add a note"}),
            );
            let run = started["run"].as_str().unwrap();
            let repo = git::discover(&top).unwrap();
            let dir = state::run_dir(&repo.common_dir, run);
            std::fs::write(
                dir.join("signals.json"),
                json!({
                    "base":null, "signals":[], "steps":["build","review","build"],
                    "notRun":[], "reviewers":[], "size":"quick",
                })
                .to_string(),
            )
            .unwrap();
            let mut st = state::load_from_dir(&dir, run).unwrap();
            st.open = 2;
            state::save_atomic(&dir, &st).unwrap();
            append_fixture_pass(&top, run, "build");
            let chain = adlc_evidence::checked_chain(&top, run).unwrap();
            assert_eq!(chain.len(), 1, "{name}");
            let recorded = match tip {
                None => None,
                Some("chain") => Some(chain.last().unwrap().0.clone()),
                Some("missing") => Some("0".repeat(40)),
                Some(_) => unreachable!(),
            };
            if let Some(position) = position {
                abandon_marker_at(&dir, "build", position, recorded.as_deref());
            } else {
                abandon_marker(&dir, Some("build"), recorded.as_deref());
            }
            let mut request = json!({"op":"done","session":"s-1"});
            if named {
                request["step"] = json!("build");
            }
            let reply = ask(&engine, request);
            let ran = dir.join("repeated-check-ran").exists();
            match expected {
                Some(code) => {
                    assert_eq!(reply["refusal"]["code"], code, "{name}: {reply}");
                    if code == "not-ready" {
                        assert!(ran, "{name}: check did not run");
                        assert!(
                            crate::done_running::interrupted(&dir).unwrap().is_none(),
                            "{name}"
                        );
                    } else {
                        assert!(!ran, "{name}: check ran");
                        assert!(
                            crate::done_running::interrupted(&dir).unwrap().is_some(),
                            "{name}"
                        );
                    }
                }
                None => {
                    assert_eq!(reply["step"], "build", "{name}: {reply}");
                    assert!(!ran, "{name}: check ran");
                    assert!(
                        crate::done_running::interrupted(&dir).unwrap().is_none(),
                        "{name}"
                    );
                }
            }
            assert_eq!(state::load_from_dir(&dir, run).unwrap().open, 2, "{name}");
            assert_eq!(
                adlc_evidence::checked_chain(&top, run).unwrap(),
                chain,
                "{name}"
            );
        }
        fn advisory_fixture_check(ctx: &crate::steps::CheckCtx) -> crate::steps::Outcome {
            if ctx.on_done {
                std::fs::write(ctx.state_dir.join("advisory-check-ran"), "ran").unwrap();
                std::fs::write(
                    ctx.state_dir.join(crate::advisory_step::RECORD_FILE),
                    "overwritten",
                )
                .unwrap();
            }
            crate::steps::Outcome::Continue
        }
        for outcome in ["verdict", "not-run"] {
            let top = temp_repo(outcome);
            crate::testutil::git(
                &top,
                &[
                    "commit",
                    "--allow-empty",
                    "--no-gpg-sign",
                    "-m",
                    "Synthetic base",
                ],
            )
            .unwrap();
            let table = crate::steps::StepTable::new(vec![crate::steps::Step {
                id: "advisory-check",
                instruction: "Check advisories.",
                may_write: &[],
                why: "Synthetic",
                check: advisory_fixture_check,
                dispatch: None,
            }])
            .unwrap();
            let engine = Engine::new(top.to_path_buf(), table);
            let started = ask(
                &engine,
                json!({"op":"start","session":"s-1","request":"Add a note"}),
            );
            let run = started["run"].as_str().unwrap();
            let repo = git::discover(&top).unwrap();
            let dir = state::run_dir(&repo.common_dir, run);
            let record = json!({"result": if outcome == "verdict" { "pass" } else { "not-run" }, "reason":"Synthetic", "blocking":[], "advice":[], "accepted":[]}).to_string();
            std::fs::write(dir.join(crate::advisory_step::RECORD_FILE), &record).unwrap();
            if outcome == "not-run" {
                adlc_evidence::not_run(&adlc_evidence::NotRun {
                    repo: &top,
                    ticket: run,
                    step: "advisory-check",
                    reason: "Synthetic",
                    signals: &[],
                    signer: &adlc_evidence::Signer::Unsigned,
                })
                .unwrap();
            }
            let chain = adlc_evidence::checked_chain(&top, run).unwrap();
            if outcome == "not-run" {
                let statement: adlc_evidence::Statement =
                    serde_json::from_slice(&chain.last().expect("not-run statement").1).unwrap();
                assert_eq!(statement.predicate.step, "advisory-check");
                assert!(matches!(
                    statement.predicate.result,
                    adlc_evidence::StepResult::NotRun { .. }
                ));
            }
            abandon_marker_at(&dir, "advisory-check", 0, None);
            for named in [false, true] {
                let mut request = json!({"op":"done","session":"s-1"});
                if named {
                    request["step"] = json!("advisory-check");
                }
                let reply = ask(&engine, request);
                assert_eq!(
                    reply["refusal"]["code"], "interrupted-evidence",
                    "{outcome} named={named}: {reply}"
                );
                assert_eq!(
                    std::fs::read_to_string(dir.join(crate::advisory_step::RECORD_FILE)).unwrap(),
                    record,
                    "{outcome}"
                );
                assert!(!dir.join("advisory-check-ran").exists(), "{outcome}");
                assert_eq!(
                    state::load_from_dir(&dir, run).unwrap().open,
                    0,
                    "{outcome}"
                );
                assert_eq!(
                    adlc_evidence::checked_chain(&top, run).unwrap(),
                    chain,
                    "{outcome}"
                );
                assert!(
                    crate::done_running::interrupted(&dir).unwrap().is_some(),
                    "{outcome}"
                );
            }
        }
        // A new done that cannot read the chain tip refuses before it writes its marker.
        {
            let top = temp_repo("unreadable-tip");
            crate::testutil::git(
                &top,
                &[
                    "commit",
                    "--allow-empty",
                    "--no-gpg-sign",
                    "-m",
                    "Synthetic base",
                ],
            )
            .unwrap();
            let engine = Engine::new(top.to_path_buf(), crate::steps::stubs());
            let started = ask(
                &engine,
                json!({"op":"start","session":"s-1","request":"Add a note"}),
            );
            let run = started["run"].as_str().unwrap();
            let repo = git::discover(&top).unwrap();
            let dir = state::run_dir(&repo.common_dir, run);
            crate::testutil::git(
                &top,
                &["update-ref", &format!("refs/adlc/cert/{run}"), "HEAD"],
            )
            .unwrap();
            let before_state = std::fs::read(dir.join("state.json")).unwrap();
            let reply = ask(&engine, json!({"op":"done","session":"s-1"}));
            assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
            assert!(!dir.join("done-running.json").exists());
            assert!(!dir.join("done-interrupted.json").exists());
        }
        for (name, active, saved) in [("corrupt", "{", None), ("conflict", "{}", Some("{}"))] {
            let (_top, engine, dir, _run) = started(name);
            std::fs::write(dir.join("done-running.json"), active).unwrap();
            if let Some(saved) = saved {
                std::fs::write(dir.join("done-interrupted.json"), saved).unwrap();
            }
            for op in ["status", "next", "turn-ended", "done"] {
                let reply = ask(&engine, json!({"op":op,"session":"s-1"}));
                assert_eq!(reply["refusal"]["code"], "state-io", "{name} {op}: {reply}");
            }
            assert!(dir.join("done-interrupted.json").exists(), "{name}");
        }
    }

    /// A real `done` whose check waits: its marker exists while it runs, the turn ends meanwhile
    /// spend nothing, and after it returns the next step counts as before.
    #[cfg(unix)]
    #[test]
    fn a_done_in_another_thread_marks_itself_while_it_runs() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        use std::os::unix::process::CommandExt;

        const CHILD_TOP: &str = "ADLC_TEST_INTERRUPTED_DONE_TOP";
        const EVIDENCE_CHILD: &str = "ADLC_TEST_INTERRUPTED_EVIDENCE_TOP";
        const SUPERVISED: &str = "ADLC_TEST_DONE_RUNNING_SUPERVISED";
        const TEST: &str = "engine::adapter::done_running_tests::a_done_in_another_thread_marks_itself_while_it_runs";
        if let Some(top) = std::env::var_os(EVIDENCE_CHILD) {
            let engine = Engine::new(PathBuf::from(top), evidence_crash_table());
            let reply = ask(&engine, json!({"op":"done","session":"s-1"}));
            panic!("the evidence child returned before it was killed: {reply}");
        }
        if let Some(top) = std::env::var_os(CHILD_TOP) {
            let engine = Engine::new(PathBuf::from(top), crate::steps::stubs());
            let reply = ask(&engine, json!({"op":"done","session":"s-1"}));
            panic!("the child done returned before it was killed: {reply}");
        }
        if std::env::var_os(SUPERVISED).is_none() {
            struct SupervisedChild {
                child: std::process::Child,
                finished: bool,
            }
            impl Drop for SupervisedChild {
                fn drop(&mut self) {
                    if !self.finished {
                        // The test and its child core share this new process group. Kill both,
                        // including any blocked FIFO reader, before waiting for the test.
                        let group = format!("-{}", self.child.id());
                        let _ = std::process::Command::new("/bin/kill")
                            .args(["-s", "KILL", "--", &group])
                            .status();
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                    }
                }
            }
            let mut child = SupervisedChild {
                child: std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST, "--nocapture"])
                    .env(SUPERVISED, "1")
                    .process_group(0)
                    .spawn()
                    .unwrap(),
                finished: false,
            };
            let started = std::time::Instant::now();
            loop {
                if let Some(status) = child.child.try_wait().unwrap() {
                    child.finished = true;
                    assert!(status.success(), "supervised test failed: {status}");
                    return;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(120),
                    "supervised test timed out"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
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

        let call = format!(
            "{}-{}-{}-{}-{}",
            "a".repeat(8),
            "b".repeat(4),
            "c".repeat(4),
            "d".repeat(4),
            "e".repeat(12)
        );
        std::thread::scope(|scope| {
            let done = scope.spawn(|| {
                ask(
                    &engine,
                    json!({"op":"done","session":"s-1","checkCallId":call.as_str()}),
                )
            });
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
            for op in ["status", "status-snapshot"] {
                for (name, requested_run) in [("implicit", None), ("explicit", Some(run.as_str()))]
                {
                    let mut request = json!({"op":op,"session":"s-1"});
                    if let Some(requested_run) = requested_run {
                        request["run"] = json!(requested_run);
                    }
                    let reply = ask(&engine, request);
                    assert_eq!(reply["run"], run, "{op} {name}: {reply}");
                    assert_eq!(
                        reply["runningCheck"]["callId"], call,
                        "{op} {name}: {reply}"
                    );
                }
            }
            std::fs::write(&note, "done\n").unwrap();
            let reply = done.join().unwrap();
            assert_eq!(reply["step"], "stub-two", "{reply}");
        });
        assert_eq!(crate::done_running::running_step(&dir), None);
        let status = ask(&engine, json!({"op":"status","session":"s-1"}));
        assert!(status.get("interruptedCheck").is_none(), "{status}");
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

        // Kill a separate core process while it holds the run lock, then use a new engine.
        let (top, engine, dir, run) = started("done-running-killed");
        let notes = top
            .join(".adlc/changes")
            .join(state::folder_in_dir(&dir, &run));
        std::fs::create_dir_all(&notes).unwrap();
        let note = notes.join("stub-one.md");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&note)
                .status()
                .unwrap()
                .success()
        );
        struct ChildGuard(std::process::Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = ChildGuard(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(CHILD_TOP, top.as_os_str())
                .spawn()
                .unwrap(),
        );
        let started = std::time::Instant::now();
        while !crate::done_running::lock_busy(&dir)
            || crate::done_running::running_step(&dir).is_none()
        {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "child ended before done ran"
            );
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "child done never started"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        for op in ["status", "status-snapshot", "next", "next-snapshot"] {
            let live = ask(&engine, json!({"op":op,"session":"s-1"}));
            assert_eq!(live["runningCheck"]["step"], "stub-one", "{op}: {live}");
            assert!(live.get("dispatch").is_none(), "{op}: {live}");
        }
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        // Another operation now holds the state lock while the old marker remains.
        // None of the busy paths may attribute that lock to the dead done.
        let other = state::lock(&dir).unwrap();
        let marker = std::fs::read(dir.join("done-running.json")).unwrap();
        for op in ["status", "status-snapshot", "next", "next-snapshot"] {
            let reply = ask(&engine, json!({"op":op,"session":"s-1"}));
            assert!(reply.get("runningCheck").is_none(), "{op}: {reply}");
            assert!(
                !reply["instruction"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("A done call is running"),
                "{op}: {reply}"
            );
            assert_eq!(
                std::fs::read(dir.join("done-running.json")).unwrap(),
                marker,
                "{op}"
            );
        }
        let stop = ask(&engine, claude_stop(false));
        let nudge = stop["nudge"].as_str().unwrap();
        assert!(nudge.contains("uncertain"), "{stop}");
        assert!(!nudge.contains("is still running"), "{stop}");
        drop(other);
        let restarted = Engine::new(top.to_path_buf(), crate::steps::stubs());
        let status = ask(&restarted, json!({"op":"status","session":"s-1"}));
        assert_eq!(status["interruptedCheck"]["step"], "stub-one", "{status}");
        assert!(status.get("runningCheck").is_none(), "{status}");
        let next = ask(&restarted, json!({"op":"next","session":"s-1"}));
        assert_eq!(next["interruptedCheck"]["step"], "stub-one", "{next}");
        assert!(next["dispatch"].is_null(), "{next}");
        std::thread::scope(|scope| {
            let retry = scope.spawn(|| {
                ask(
                    &restarted,
                    json!({"op":"done","session":"s-1","checkCallId":call.as_str()}),
                )
            });
            let started = std::time::Instant::now();
            loop {
                if let Some(check) = crate::done_running::running_check(&dir, now_millis()) {
                    assert_eq!(check["callId"], call, "unexpected active marker: {check}");
                    break;
                }
                assert!(!retry.is_finished(), "retry ended before its check");
                assert!(
                    started.elapsed() < Duration::from_secs(60),
                    "retry never started"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            let status = ask(&restarted, json!({"op":"status","session":"s-1"}));
            assert_eq!(status["runningCheck"]["callId"], call, "{status}");
            std::fs::write(&note, "done\n").unwrap();
            let reply = retry.join().unwrap();
            assert_eq!(reply["step"], "stub-two", "{reply}");
        });
        assert!(crate::done_running::interrupted(&dir).unwrap().is_none());

        // A real child leaves a pass statement or closing certificate, then dies before the
        // run state is saved. A retry must not rerun or append duplicate evidence. An earlier
        // pass of the same step is before the marker's tip. A tree that moves after the kill
        // makes the pass belong to another tree, so the check runs again.
        for (name, evidence_step, earlier_pass, move_tree) in [
            ("stub-one", "stub-one", false, false),
            ("certificate", "certificate", false, false),
            ("earlier-pass", "stub-one", true, false),
            ("tree-moved", "stub-one", false, true),
        ] {
            let top = temp_repo(&format!("done-running-evidence-killed-{name}"));
            crate::testutil::git(
                &top,
                &[
                    "commit",
                    "--allow-empty",
                    "--no-gpg-sign",
                    "-m",
                    "Synthetic base",
                ],
            )
            .unwrap();
            let engine = Engine::new(top.to_path_buf(), evidence_crash_table());
            let started = ask(
                &engine,
                json!({"op":"start","session":"s-1","request":"Add a note"}),
            );
            let run = started["run"].as_str().unwrap().to_owned();
            let repo = git::discover(&top).unwrap();
            let dir = state::run_dir(&repo.common_dir, &run);
            if earlier_pass {
                append_fixture_pass(&top, &run, "stub-one");
            }
            let mut child = ChildGuard(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST, "--nocapture"])
                    .env(EVIDENCE_CHILD, top.as_os_str())
                    .env("ADLC_TEST_INTERRUPTED_EVIDENCE_STEP", evidence_step)
                    .spawn()
                    .unwrap(),
            );
            let started = std::time::Instant::now();
            while !dir.join("evidence-check-ready").exists() {
                assert!(
                    child.0.try_wait().unwrap().is_none(),
                    "evidence child ended before its pass"
                );
                assert!(
                    started.elapsed() < Duration::from_secs(60),
                    "evidence child never recorded its pass"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            let before = adlc_evidence::checked_chain(&top, &run).unwrap();
            assert_eq!(before.len(), if earlier_pass { 2 } else { 1 }, "{name}");
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            assert_eq!(state::load_from_dir(&dir, &run).unwrap().open, 0);
            if move_tree {
                std::fs::create_dir_all(top.join("src")).unwrap();
                std::fs::write(top.join("src/moved.txt"), "moved\n").unwrap();
                crate::testutil::git(&top, &["add", "src/moved.txt"]).unwrap();
                crate::testutil::git(
                    &top,
                    &["commit", "--no-gpg-sign", "-m", "chore: move the tree"],
                )
                .unwrap();
            }
            let restarted = Engine::new(top.to_path_buf(), evidence_crash_table());
            // An older marker with no chain tip cannot prove which attempt wrote the pass.
            // The retry refuses and changes nothing.
            let marker_path = if dir.join("done-running.json").exists() {
                dir.join("done-running.json")
            } else {
                dir.join("done-interrupted.json")
            };
            let saved_marker = std::fs::read_to_string(&marker_path).unwrap();
            let mut old: Value = serde_json::from_str(&saved_marker).unwrap();
            assert!(old.get("chainTip").is_some(), "{old}");
            old.as_object_mut().unwrap().remove("chainTip");
            std::fs::write(&marker_path, old.to_string()).unwrap();
            for request in [
                json!({"op":"done","session":"s-1"}),
                json!({"op":"done","session":"s-1","step":"stub-one"}),
            ] {
                let reply = ask(&restarted, request);
                assert_eq!(reply["refusal"]["code"], "interrupted-evidence", "{reply}");
                assert_eq!(state::load_from_dir(&dir, &run).unwrap().open, 0);
                assert_eq!(
                    std::fs::read_to_string(dir.join("evidence-check-attempts")).unwrap(),
                    "1"
                );
                assert_eq!(adlc_evidence::checked_chain(&top, &run).unwrap(), before);
                assert!(crate::done_running::interrupted(&dir).unwrap().is_some());
            }
            // With the tip that this attempt recorded, the retry finishes the step from the
            // recorded pass: the check does not run again and no statement is appended. A pass
            // for another tree runs the check again.
            let current_marker = if dir.join("done-running.json").exists() {
                dir.join("done-running.json")
            } else {
                dir.join("done-interrupted.json")
            };
            std::fs::write(&current_marker, &saved_marker).unwrap();
            let reply = ask(&restarted, json!({"op":"done","session":"s-1"}));
            if move_tree {
                assert_eq!(reply["refusal"]["code"], "not-ready", "{name}: {reply}");
                assert_eq!(
                    std::fs::read_to_string(dir.join("evidence-check-attempts")).unwrap(),
                    "2",
                    "{name}"
                );
                assert_eq!(
                    adlc_evidence::checked_chain(&top, &run).unwrap(),
                    before,
                    "{name}"
                );
                assert_eq!(state::load_from_dir(&dir, &run).unwrap().open, 0, "{name}");
                assert!(
                    crate::done_running::interrupted(&dir).unwrap().is_none(),
                    "{name}"
                );
                continue;
            }
            assert_eq!(reply["ok"], true, "{name}: {reply}");
            assert_eq!(
                std::fs::read_to_string(dir.join("evidence-check-attempts")).unwrap(),
                "1",
                "{name}"
            );
            let after_chain = adlc_evidence::checked_chain(&top, &run).unwrap();
            let step_of = |bytes: &[u8]| {
                serde_json::from_slice::<Value>(bytes).unwrap()["predicate"]["step"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            };
            let steps: Vec<_> = after_chain.iter().map(|(_, b)| step_of(b)).collect();
            assert_eq!(
                after_chain.iter().take(before.len()).collect::<Vec<_>>(),
                before.iter().collect::<Vec<_>>(),
                "{name}: {steps:?}"
            );
            assert!(
                after_chain.len() == before.len()
                    || steps
                        .last()
                        .is_some_and(|step| adlc_evidence::closing(step)),
                "{name}: {steps:?}"
            );
            assert!(crate::done_running::interrupted(&dir).unwrap().is_none());
            assert_eq!(state::load_from_dir(&dir, &run).unwrap().open, 1, "{reply}");
        }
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
        let (top, engine, dir, run) = started("done-running-status");
        // Use a title rule with {status}, so the progress of the running check shows in the title.
        let settings = top.join("settings.json");
        let _settings = crate::settings::test_settings(&settings);
        std::fs::write(
            &settings,
            r#"{"session":{"titleRule":"{phase-value} · {status} · {title}"}}"#,
        )
        .unwrap();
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
            // No earlier passing check of `build` is recorded, so ADLC gives no estimate.
            assert!(check.get("estimate").is_none(), "{reply}");
            // A cancel never ends the process that asks: only another core process can.
            let cancel = ask(&engine, json!({"op":"cancel","session":"s-1"}));
            assert_eq!(cancel["ok"], true, "{cancel}");
            assert_eq!(cancel["cancelled"], false, "{cancel}");
            // The title names the progress of the running check after the open step, with no
            // label and no wait mark. The open step of this stub run has no phase.
            let title = reply["sessionTitle"].as_str().unwrap_or_default();
            assert_eq!(title, "stub-one · 0/1 targets finished", "{reply}");
            assert!(!title.contains("./cargo test"), "{reply}");
            assert!(!title.contains(target), "{reply}");
            assert!(!title.contains('⏳'), "{reply}");
            let snapshot = ask(&engine, json!({"op":"status-snapshot","session":"s-1"}));
            assert_eq!(
                snapshot["sessionTitle"], reply["sessionTitle"],
                "{snapshot}"
            );
            assert_eq!(snapshot["runningCheck"]["step"], "build", "{snapshot}");
            for op in ["status", "status-snapshot"] {
                let child = ask(&engine, json!({"op":op,"session":"child"}));
                assert_eq!(child["runningCheck"]["command"]["kind"], "test", "{child}");
                assert!(child.get("sessionTitle").is_none(), "{child}");
                assert!(child.get("taskName").is_none(), "{child}");
            }
            // A child of the run, such as the builder that runs done, names the root's
            // checking title with `titleSession`.
            state::record_parent(&top.join(".git"), "builder-child", "s-1").unwrap();
            let child = ask(&engine, json!({"op":"status","session":"builder-child"}));
            assert_eq!(child["sessionTitle"], reply["sessionTitle"], "{child}");
            assert_eq!(child["titleSession"], "s-1", "{child}");
            assert!(child.get("taskName").is_none(), "{child}");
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
        // Offering a remote answer normally records a question generation. A status while
        // done holds the lock must neither create it nor run remote decision pickup.
        crate::testutil::git(&top, &["remote", "add", "origin", "."]).unwrap();
        let mut st = state::load_from_dir(&dir, &run).unwrap();
        st.waiting_for = WaitingFor::Owner;
        st.questions.push(state::Question {
            id: "handover-stub-one".into(),
            text: "Choose how to continue.".into(),
            options: vec!["retry".into(), "stop".into()],
            ..Default::default()
        });
        state::save_atomic(&dir, &st).unwrap();
        let state_before = std::fs::read(dir.join("state.json")).unwrap();
        let log_before = std::fs::read(dir.join("log.jsonl")).unwrap();
        let reply = ask(&engine, json!({"op":"status","session":"s-1"}));
        assert!(reply.get("answerElsewhere").is_none(), "{reply}");
        assert!(!dir.join("remote-questions.json").exists());
        assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), state_before);
        assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), log_before);
        assert_eq!(reply["runningCheck"]["command"], Value::Null, "{reply}");
        // A marker that a process left beside a free lock is ignored.
        drop(marker);
        drop(lock);
        let reply = ask(&engine, json!({"op":"status","session":"s-1"}));
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply.get("runningCheck").is_none(), "{reply}");
        let view = crate::dashboard::collect(&top, None, false, now_millis()).unwrap();
        assert!(view.runs[0].running_check.is_none());
        // A passing check records its time. A later check of the same step gets an estimate
        // from it; a check of another step gets none.
        let (top, engine, dir, run) = started("done-running-estimate");
        let notes = top
            .join(".adlc/changes")
            .join(state::folder_in_dir(&dir, &run));
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("stub-one.md"), "done\n").unwrap();
        let passed = ask(
            &engine,
            json!({"op":"done","session":"s-1","step":"stub-one"}),
        );
        assert_eq!(passed["step"], "stub-two", "{passed}");
        for (step, samples) in [("stub-one", json!(1)), ("stub-two", Value::Null)] {
            let lock = state::lock(&dir).unwrap();
            let mut marker = crate::done_running::Marker::begin(&dir, "s-1", Some(step));
            let reply = ask(&engine, json!({"op":"status","session":"s-1"}));
            let estimate = &reply["runningCheck"]["estimate"];
            assert_eq!(estimate["samples"], samples, "{step}: {reply}");
            if samples.is_number() {
                assert!(
                    estimate["leftMs"].as_u64() <= estimate["ms"].as_u64(),
                    "{reply}"
                );
            }
            marker.complete();
            drop(marker);
            drop(lock);
        }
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
            let mut marker = with_marker
                .then(|| crate::done_running::Marker::begin(&dir, "s-1", Some("stub-one")));
            let reply = ask(
                &sibling_engine,
                json!({"op":"turn-ended","session":session,"turnId":turn_id}),
            );
            assert_eq!(reply["ok"], true, "{turn_id}: {reply}");
            assert_eq!(reply["nudge"], Value::Null, "{turn_id}: {reply}");
            if let Some(marker) = &mut marker {
                marker.complete();
            }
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
        let (_top, engine, dir, run) = started("done-running-after-done");
        let reply = ask(&engine, json!({"op":"done","session":"s-1"}));
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(crate::done_running::running_step(&dir), None);
        let before_state = std::fs::read(dir.join("state.json")).unwrap();
        let before_log = std::fs::read(dir.join("log.jsonl")).unwrap();
        let group = dir.join(adlc_packs::command::GROUPS_DIR).join("stale.json");
        std::fs::create_dir_all(group.parent().unwrap()).unwrap();
        std::fs::write(&group, "{}").unwrap();
        let snapshot = ask(&engine, json!({"op":"status-snapshot","session":"s-1"}));
        assert_eq!(snapshot["ok"], true, "{snapshot}");
        assert!(snapshot.get("interruptedCheck").is_none(), "{snapshot}");
        assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
        assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
        assert_eq!(std::fs::read(&group).unwrap(), b"{}");
        let mut newer: Value = serde_json::from_slice(&before_state).unwrap();
        newer["writer"] = json!({"version":"999.0.0","build":"synthetic"});
        std::fs::write(dir.join("state.json"), newer.to_string()).unwrap();
        let newer_bytes = std::fs::read(dir.join("state.json")).unwrap();
        let refused = ask(
            &engine,
            json!({"op":"status-snapshot","session":"s-1","run":run.as_str()}),
        );
        assert_eq!(refused["refusal"]["code"], "core-too-old", "{refused}");
        assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), newer_bytes);
        assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
        for (name, writer, expected) in [
            (
                "newer",
                Some(json!({"version":"999.0.0","build":"synthetic"})),
                Some("core-too-old"),
            ),
            (
                "invalid",
                Some(json!({"version":false})),
                Some("state-unreadable"),
            ),
            (
                "older",
                Some(json!({"version":"0.0.1","build":"synthetic"})),
                None,
            ),
            ("legacy", None, None),
        ] {
            let mut state: Value = serde_json::from_slice(&before_state).unwrap();
            if let Some(writer) = writer {
                state["writer"] = writer;
            } else {
                state.as_object_mut().unwrap().remove("writer");
            }
            std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
            let before = std::fs::read(dir.join("state.json")).unwrap();
            for busy in [false, true] {
                let lock = busy.then(|| state::lock(&dir).unwrap());
                let mut marker =
                    busy.then(|| crate::done_running::Marker::begin(&dir, "s-1", Some("stub-one")));
                let marker_before =
                    busy.then(|| std::fs::read(dir.join("done-running.json")).unwrap());
                for op in ["status-snapshot", "next-snapshot"] {
                    let reply = ask(&engine, json!({"op":op,"session":"s-1","run":run.as_str()}));
                    if let Some(code) = expected {
                        assert_eq!(
                            reply["refusal"]["code"], code,
                            "{name} {op} busy={busy}: {reply}"
                        );
                    } else {
                        assert_eq!(reply["ok"], true, "{name} {op} busy={busy}: {reply}");
                    }
                    assert_eq!(
                        std::fs::read(dir.join("state.json")).unwrap(),
                        before,
                        "{name} {op}"
                    );
                    assert_eq!(
                        std::fs::read(dir.join("log.jsonl")).unwrap(),
                        before_log,
                        "{name} {op}"
                    );
                    assert_eq!(std::fs::read(&group).unwrap(), b"{}", "{name} {op}");
                    if let Some(marker_before) = &marker_before {
                        assert_eq!(
                            &std::fs::read(dir.join("done-running.json")).unwrap(),
                            marker_before,
                            "{name} {op}"
                        );
                    }
                }
                if let Some(marker) = &mut marker {
                    marker.complete();
                }
                drop(marker);
                drop(lock);
            }
        }
        // A newer core saves between the initial lookup and the busy snapshot reply.
        for op in ["status-snapshot", "next-snapshot"] {
            std::fs::write(dir.join("state.json"), &before_state).unwrap();
            let lock = state::lock(&dir).unwrap();
            let mut marker = crate::done_running::Marker::begin(&dir, "s-1", Some("stub-one"));
            let marker_before = std::fs::read(dir.join("done-running.json")).unwrap();
            std::thread::scope(|scope| {
                let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
                let (resume_tx, resume_rx) = std::sync::mpsc::channel();
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                let engine = &engine;
                let run = run.as_str();
                scope.spawn(move || {
                    crate::engine::dispatch::before_wait_writer_read(move || {
                        arrived_tx.send(()).unwrap();
                        resume_rx.recv().unwrap();
                    });
                    reply_tx
                        .send(ask(engine, json!({"op":op,"session":"s-1","run":run})))
                        .unwrap();
                });
                arrived_rx.recv_timeout(Duration::from_secs(20)).unwrap();
                std::fs::write(dir.join("state.json"), &newer_bytes).unwrap();
                resume_tx.send(()).unwrap();
                let reply = reply_rx.recv_timeout(Duration::from_secs(20)).unwrap();
                assert_eq!(reply["refusal"]["code"], "core-too-old", "{op}: {reply}");
                assert_eq!(
                    std::fs::read(dir.join("state.json")).unwrap(),
                    newer_bytes,
                    "{op}"
                );
                assert_eq!(
                    std::fs::read(dir.join("log.jsonl")).unwrap(),
                    before_log,
                    "{op}"
                );
                assert_eq!(
                    std::fs::read(dir.join("done-running.json")).unwrap(),
                    marker_before,
                    "{op}"
                );
            });
            marker.complete();
            drop(marker);
            drop(lock);
        }
        let mut eval_state: Value = serde_json::from_slice(&before_state).unwrap();
        eval_state["eval"] = json!(true);
        std::fs::write(dir.join("state.json"), eval_state.to_string()).unwrap();
        let eval_bytes = std::fs::read(dir.join("state.json")).unwrap();
        let refused = ask(
            &engine,
            json!({"op":"status-snapshot","session":"s-1","run":run.as_str()}),
        );
        assert_eq!(refused["refusal"]["code"], "eval-mismatch", "{refused}");
        assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), eval_bytes);
        assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
        std::fs::write(dir.join("state.json"), &before_state).unwrap();
        std::fs::rename(dir.join("state.lock"), dir.join("saved-lock")).unwrap();
        let missing = ask(&engine, json!({"op":"status-snapshot","session":"s-1"}));
        assert_eq!(missing["refusal"]["code"], "state-io", "{missing}");
        assert!(!dir.join("state.lock").exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("saved-lock"), dir.join("state.lock")).unwrap();
            let linked = ask(&engine, json!({"op":"status-snapshot","session":"s-1"}));
            assert_eq!(linked["refusal"]["code"], "state-io", "{linked}");
            assert!(
                std::fs::symlink_metadata(dir.join("state.lock"))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
            assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);
            std::fs::remove_file(dir.join("state.lock")).unwrap();
        }
        std::fs::rename(dir.join("saved-lock"), dir.join("state.lock")).unwrap();

        for (name, expected) in [
            ("eval", "eval-mismatch"),
            ("adoption", "resume-confirmation-required"),
            ("binding", "table-unknown"),
        ] {
            let (_top, engine, dir, run) = started(name);
            match name {
                "eval" => {
                    let mut state: Value =
                        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap())
                            .unwrap();
                    state["eval"] = json!(true);
                    std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
                }
                "adoption" => {
                    let st = state::load_from_dir(&dir, &run).unwrap();
                    let mut policy = crate::adoption::Policy::load(&dir).unwrap();
                    policy.record(&st, "s-1").unwrap();
                    policy.save(&dir).unwrap();
                }
                "binding" => std::fs::remove_file(dir.join("step-table.json")).unwrap(),
                _ => unreachable!(),
            }
            let reply = ask(&engine, json!({"op":"done","session":"s-1","run":run}));
            assert_eq!(reply["refusal"]["code"], expected, "{name}: {reply}");
            assert!(
                crate::done_running::interrupted(&dir).unwrap().is_none(),
                "{name}"
            );
        }

        for (name, failure, retry) in [
            ("initial-log", "log", false),
            ("retry-log", "log", true),
            ("initial-state", "state", false),
            ("retry-state", "state", true),
            ("initial-marker", "marker", false),
            ("retry-marker", "marker", true),
        ] {
            let (top, engine, dir, run) = started(name);
            let notes = top
                .join(".adlc/changes")
                .join(state::folder_in_dir(&dir, &run));
            std::fs::create_dir_all(&notes).unwrap();
            std::fs::write(notes.join("stub-one.md"), "done\n").unwrap();
            if retry {
                abandon_marker(&dir, Some("stub-one"), None);
            }
            let blocked = match failure {
                "log" => {
                    std::fs::rename(dir.join("log.jsonl"), dir.join("saved-log")).unwrap();
                    dir.join("log.jsonl")
                }
                "state" => dir.join("state.json.tmp"),
                "marker" if retry => dir.join("done-interrupted.json.tmp"),
                "marker" => dir.join("done-running.json.tmp"),
                _ => unreachable!(),
            };
            std::fs::create_dir(&blocked).unwrap();
            let reply = ask(&engine, json!({"op":"done","session":"s-1"}));
            assert_eq!(reply["refusal"]["code"], "state-io", "{name}: {reply}");
            let state = state::load_from_dir(&dir, &run).unwrap();
            if failure == "log" {
                assert_eq!(state.open, 1, "{name}: {reply}");
            } else {
                assert_eq!(state.open, 0, "{name}: {reply}");
            }
            std::fs::remove_dir(&blocked).unwrap();
            if failure == "log" {
                std::fs::rename(dir.join("saved-log"), dir.join("log.jsonl")).unwrap();
            }
            let marker = crate::done_running::interrupted(&dir).unwrap();
            if failure == "marker" && !retry {
                assert!(marker.is_none(), "{name}");
            } else {
                assert_eq!(marker.unwrap()["step"], "stub-one", "{name}");
                let status = ask(&engine, json!({"op":"status","session":"s-1"}));
                assert_eq!(
                    status["interruptedCheck"]["step"], "stub-one",
                    "{name}: {status}"
                );
            }
        }

        // A snapshot that found the lock busy remains read-only even after it becomes free.
        let (_top, engine, dir, _run) = started("snapshot-unlocks");
        let before_state = std::fs::read(dir.join("state.json")).unwrap();
        let before_log = std::fs::read(dir.join("log.jsonl")).unwrap();
        let group = dir.join(adlc_packs::command::GROUPS_DIR).join("stale.json");
        std::fs::create_dir_all(group.parent().unwrap()).unwrap();
        std::fs::write(&group, "{}").unwrap();
        let lock = state::lock(&dir).unwrap();
        let marker = crate::done_running::Marker::begin(&dir, "s-1", Some("stub-one"));
        let marker_bytes = std::fs::read(dir.join("done-running.json")).unwrap();
        std::thread::scope(|scope| {
            let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
            let (resume_tx, resume_rx) = std::sync::mpsc::channel();
            let (reply_tx, reply_rx) = std::sync::mpsc::channel();
            let engine = &engine;
            scope.spawn(move || {
                crate::engine::dispatch::after_status_snapshot_busy(move || {
                    arrived_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                });
                reply_tx
                    .send(ask(engine, json!({"op":"status-snapshot","session":"s-1"})))
                    .unwrap();
            });
            arrived_rx.recv_timeout(Duration::from_secs(20)).unwrap();
            drop(marker);
            drop(lock);
            resume_tx.send(()).unwrap();
            let reply = reply_rx.recv_timeout(Duration::from_secs(20)).unwrap();
            assert_eq!(reply["ok"], true, "{reply}");
            assert!(reply.get("runningCheck").is_none(), "{reply}");
            assert_eq!(reply["interruptedCheck"]["step"], "stub-one", "{reply}");
        });
        assert_eq!(
            std::fs::read(dir.join("done-running.json")).unwrap(),
            marker_bytes
        );
        assert!(!dir.join("done-interrupted.json").exists());
        assert_eq!(std::fs::read(&group).unwrap(), b"{}");
        assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before_state);
        assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), before_log);

        // Route updates acquire the lock before the main dispatch lock. They must also
        // return a wait packet when done wins the race after the first probe.
        for name in ["route-changed", "route-restored"] {
            let (_top, engine, dir, run) = started(name);
            let mut st = state::load_from_dir(&dir, &run).unwrap();
            let mut routes = crate::routes::for_run();
            if name == "route-changed" {
                routes.insert(
                    crate::routes::CURL_PROGRAM.into(),
                    json!(format!("sha256:{}", "a".repeat(64))),
                );
            } else {
                st.route_change = Some(state::RouteChange {
                    snapshot_digest: format!("sha256:{}", "b".repeat(64)),
                    changed: vec![crate::routes::CURL_PROGRAM.into()],
                    notified: false,
                    at: 1,
                });
            }
            st.routes = Some(routes);
            state::save_atomic(&dir, &st).unwrap();
            let before = std::fs::read(dir.join("state.json")).unwrap();
            let log = std::fs::read(dir.join("log.jsonl")).unwrap();
            let reply = race_prelock(&engine, &dir, "next");
            assert_eq!(reply["runningCheck"]["step"], "stub-one", "{name}: {reply}");
            assert!(reply["dispatch"].is_null(), "{name}: {reply}");
            assert_eq!(
                std::fs::read(dir.join("state.json")).unwrap(),
                before,
                "{name}"
            );
            assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), log, "{name}");
        }

        // An unseen remote decision is not applied or marked seen if done takes the run
        // before fetch or just after it. It remains eligible after the check ends.
        for (op, fetched) in [
            ("status", false),
            ("next", false),
            ("status", true),
            ("next", true),
        ] {
            let (top, engine, dir, run) = started(op);
            let remote = temp_repo("view-remote-origin");
            crate::testutil::git(
                &remote,
                &[
                    "commit",
                    "--allow-empty",
                    "--no-gpg-sign",
                    "-m",
                    "Synthetic",
                ],
            )
            .unwrap();
            let name = format!("20260101T000000Z-remote-{}", "a".repeat(12));
            let reference = format!("refs/adlc/remote/{run}/{name}");
            crate::testutil::git(&remote, &["update-ref", &reference, "HEAD"]).unwrap();
            crate::testutil::git(&top, &["remote", "add", "origin", remote.to_str().unwrap()])
                .unwrap();
            let mut st = state::load_from_dir(&dir, &run).unwrap();
            st.waiting_for = WaitingFor::Owner;
            state::save_atomic(&dir, &st).unwrap();
            let before = std::fs::read(dir.join("state.json")).unwrap();
            let log = std::fs::read(dir.join("log.jsonl")).unwrap();
            let reply = if fetched {
                race_decision_lock(&engine, &dir, op)
            } else {
                race_prelock(&engine, &dir, op)
            };
            assert_eq!(
                reply["runningCheck"]["step"], "stub-one",
                "{op} {fetched}: {reply}"
            );
            assert!(!dir.join("remote.json").exists(), "{op} {fetched}");
            assert_eq!(
                std::fs::read(dir.join("state.json")).unwrap(),
                before,
                "{op} {fetched}"
            );
            assert_eq!(
                std::fs::read(dir.join("log.jsonl")).unwrap(),
                log,
                "{op} {fetched}"
            );
            assert_eq!(
                crate::testutil::git(&top, &["show-ref", "--verify", "--quiet", &reference])
                    .is_ok(),
                fetched,
                "{op} {fetched}"
            );
            // With the lock free, pickup checks the same ref and records its invalid fixture.
            let _ = ask(&engine, json!({"op":op,"session":"s-1"}));
            assert!(dir.join("remote.json").exists(), "{op} {fetched}");
        }

        // The run becomes busy after the first probe but before the actual view lock.
        for op in ["status", "next"] {
            let (_top, engine, dir, _run) = started(op);
            std::thread::scope(|scope| {
                let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
                let (resume_tx, resume_rx) = std::sync::mpsc::channel();
                let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                let engine = &engine;
                scope.spawn(move || {
                    crate::engine::dispatch::before_view_lock(move || {
                        arrived_tx.send(()).unwrap();
                        resume_rx.recv().unwrap();
                    });
                    reply_tx
                        .send(ask(engine, json!({"op":op,"session":"s-1"})))
                        .unwrap();
                });
                arrived_rx.recv_timeout(Duration::from_secs(20)).unwrap();
                let lock = state::lock(&dir).unwrap();
                let mut marker = crate::done_running::Marker::begin(&dir, "s-1", Some("stub-one"));
                resume_tx.send(()).unwrap();
                let reply = reply_rx
                    .recv_timeout(Duration::from_secs(20))
                    .expect("view waited behind done");
                assert_eq!(reply["runningCheck"]["step"], "stub-one", "{op}: {reply}");
                assert!(reply["dispatch"].is_null(), "{op}: {reply}");
                marker.complete();
                drop(marker);
                drop(lock);
            });
        }
    }
}
