//! Pure state and clock derivation. Polling is not progress.
use super::{ABANDON_AFTER, IDLE_AFTER, STALL_AFTER, State};
use crate::state::{RunState, RunStatus, WaitingFor};
use serde_json::Value;

#[derive(Debug, Default, Clone)]
pub struct LogFacts {
    pub started: u64,
    pub last_event: u64,
    pub step_since: u64,
    /// The time that the open step waited for the owner in waits that have ended.
    pub step_owner_wait: u64,
    pub waiting_since: Option<u64>,
    pub finished: Option<u64>,
}

impl LogFacts {
    pub fn from_entries(st: &RunState, entries: &[Value]) -> Self {
        let mut facts = Self::default();
        let mut last_step = None;
        let mut saw_event = false;
        let mut saw_step = false;
        let mut waiting_fallback = 0;
        // The start of an owner wait, as the step timing of `status` counts it.
        let mut owner_wait: Option<u64> = None;
        for entry in entries {
            let Some(ts) = entry["ts"].as_u64() else {
                continue;
            };
            let op = entry["request"]["op"].as_str().unwrap_or_default();
            if !matches!(
                op,
                "start" | "next" | "done" | "answer" | "turn-ended" | "stop"
            ) && entry.get("event").is_none()
                && entry["type"] != "certificate"
            {
                continue;
            }
            if !saw_event {
                facts.started = ts;
                facts.step_since = ts;
                waiting_fallback = ts;
                saw_event = true;
            }
            facts.last_event = facts.last_event.max(ts);
            let reply = &entry["reply"];
            let completed_packet = reply["ok"] == true
                && reply.get("step") == Some(&Value::Null)
                && reply["position"].as_array().is_some_and(|position| {
                    position.len() == 2
                        && position[0].as_u64().is_some()
                        && position[0] == position[1]
                });
            if completed_packet || reply["finished"] == true || reply["status"] == "finished" {
                facts.finished.get_or_insert(ts);
            }
            let accepted_answer = op == "answer" && reply["ok"] == true;
            if accepted_answer {
                facts.waiting_since = None;
                waiting_fallback = ts;
            }
            if facts.waiting_since.is_none()
                && !accepted_answer
                && reply["questions"].as_array().is_some_and(|qs| {
                    qs.iter()
                        .any(|q| st.questions.iter().any(|open| q["id"] == open.id))
                })
            {
                facts.waiting_since = Some(ts);
            }
            if reply["ok"] == true {
                if reply["waitingFor"] == "owner" && reply["step"].is_string() {
                    owner_wait.get_or_insert(ts);
                } else if (reply["waitingFor"] == "agent"
                    || (op == "stop" && reply["status"] == "stopped"))
                    && let Some(since) = owner_wait.take()
                {
                    let since = since.max(facts.step_since);
                    facts.step_owner_wait = facts
                        .step_owner_wait
                        .saturating_add(ts.saturating_sub(since));
                }
            }
            // Only accepted packets describe the step entered; a refused call
            // must not reset the clock merely by naming the requested step.
            if reply["ok"] == true
                && let Some(step) = reply["step"].as_str()
            {
                if !saw_step || last_step.as_deref() != Some(step) {
                    facts.step_since = ts;
                    facts.step_owner_wait = 0;
                }
                saw_step = true;
                last_step = Some(step.to_owned());
            }
        }
        if matches!(st.waiting_for, WaitingFor::Owner | WaitingFor::Engineer) {
            facts.waiting_since = Some(facts.waiting_since.unwrap_or(waiting_fallback));
        } else {
            facts.waiting_since = None;
        }
        if st.status == RunStatus::Finished && facts.finished.is_none() {
            // Older logs may not carry a finish marker. Use a fixed counted
            // timestamp rather than letting later polling postpone expiry.
            facts.finished = Some(facts.started);
        }
        facts
    }
}

pub(super) fn undo_stopped(st: &RunState) -> bool {
    st.status == RunStatus::Stopped
        && st
            .stopped
            .as_ref()
            .is_some_and(|stop| stop["policy"] == "undo")
}

/// How the run is going (contract §7, "Dashboard", "Health"). A stop by the owner or the leader chat
/// is not a problem; any other stop is. At the current step, a counted refusal or a failure that
/// repeats after a retry is a warning, until the next `done` passes.
pub fn health(st: &RunState, state: State, step: Option<&str>) -> super::Health {
    use super::Health;
    match state {
        State::Failed => return Health::Error,
        State::Stopped => {
            let by = st.stopped.as_ref().and_then(|stop| stop["by"].as_str());
            return if matches!(by, Some("owner" | "leader") | None) {
                Health::Ok
            } else {
                Health::Error
            };
        }
        State::Done | State::Abandoned | State::Starting => return Health::Ok,
        _ => {}
    }
    let Some(step) = step else {
        return Health::Ok;
    };
    let refused = st
        .counted_refusal
        .as_ref()
        .is_some_and(|refusal| refusal.step == step);
    let repeats = st
        .retried
        .as_ref()
        .is_some_and(|retried| retried.step == step);
    if refused || repeats {
        Health::Warning
    } else {
        Health::Ok
    }
}

pub fn classify(st: &RunState, facts: &LogFacts, now: u64) -> Option<State> {
    match st.status {
        RunStatus::Stopped if undo_stopped(st) => return Some(State::Failed),
        RunStatus::Stopped => return Some(State::Stopped),
        RunStatus::Finished => return Some(State::Done),
        RunStatus::Open => {}
    }
    if st.questions.iter().any(|q| q.id.starts_with("handover-")) {
        return Some(State::Failed);
    }
    if matches!(st.waiting_for, WaitingFor::Owner | WaitingFor::Engineer) {
        return Some(State::Waiting);
    }
    let age = now.saturating_sub(facts.last_event);
    Some(if age >= ABANDON_AFTER {
        State::Abandoned
    } else if age >= STALL_AFTER {
        State::Stalled
    } else if age >= IDLE_AFTER {
        State::Idle
    } else {
        State::Working
    })
}
