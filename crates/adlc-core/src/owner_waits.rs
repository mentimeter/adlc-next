//! The owner waits that the core may save after planning (contract §7.2, "Owner waits after
//! planning"). Every question and wait state that a run saves after its first `plan-approval`
//! step must match this list. A debug build checks each save, so a test that makes the core
//! ask something new after planning fails until the list and its vectors name the new ask.
use crate::state::{self, RunState, RunStatus, WaitingFor};
use std::path::Path;

/// How a question id matches one entry of the list.
#[derive(Debug, Clone, Copy)]
pub enum Match {
    /// The id is this text.
    Exact(&'static str),
    /// The id starts with this text and has more after it.
    Prefix(&'static str),
    /// A planner question: `D` and a number.
    Planner,
}

impl Match {
    fn matches(self, id: &str) -> bool {
        match self {
            Self::Exact(text) => id == text,
            Self::Prefix(prefix) => id.len() > prefix.len() && id.starts_with(prefix),
            Self::Planner => crate::answer_choice::is_planner_question(id),
        }
    }
}

/// The owner questions that the core may save after planning, by the pattern that the
/// vectors name.
pub const QUESTIONS: &[(&str, Match)] = &[
    // The handover after the tries, an immediate cause, setup or spent reminders.
    (
        "handover-<step>",
        Match::Prefix(crate::engine::HANDOVER_PREFIX),
    ),
    // A step that could not run, such as review without a provider key.
    ("not-run-<step>", Match::Prefix("not-run-")),
    // An advisory that blocks the run.
    (
        "advisory-<id>",
        Match::Prefix(crate::advisory_step::QUESTION_PREFIX),
    ),
    // A plan approval that a late signal or a lapsed policy decision reopens.
    ("approval-<digest>", Match::Prefix("approval-")),
    // The settle question before a reopened approval.
    (
        "settle-first",
        Match::Exact(crate::settle_question::QUESTION),
    ),
    // A planner question that a re-plan adds after the owner chose `change`.
    ("D<n>", Match::Planner),
    // The run's pull request was merged before the run finished.
    ("pull-request-merged", Match::Exact("pull-request-merged")),
];

/// The wait states that a run may save after planning.
pub const STATES: &[WaitingFor] = &[WaitingFor::Agent, WaitingFor::Owner];

/// The pattern of the list entry that `id` matches, if any.
pub fn pattern(id: &str) -> Option<&'static str> {
    QUESTIONS
        .iter()
        .find(|(_, rule)| rule.matches(id))
        .map(|(pattern, _)| *pattern)
}

/// Whether the step at index `open` of the run's step list comes after the run's first
/// `plan-approval` step. A step list without `plan-approval` has no such step.
pub fn past_approval(steps: &[String], open: usize) -> bool {
    steps
        .iter()
        .position(|id| id == "plan-approval")
        .is_some_and(|approval| open > approval)
}

/// The problems of a state that `run_dir`'s run would save after planning: each question
/// and wait state that the list does not name. Empty before planning ends and for a
/// stopped run.
pub fn unlisted(steps: &[String], st: &RunState) -> Vec<String> {
    if st.status == RunStatus::Stopped || !past_approval(steps, st.open) {
        return Vec::new();
    }
    let mut problems: Vec<String> = st
        .questions
        .iter()
        .filter(|q| pattern(&q.id).is_none())
        .map(|q| format!("question `{}`", q.id))
        .collect();
    if !STATES.contains(&st.waiting_for) {
        problems.push(format!("wait state `{:?}`", st.waiting_for));
    }
    problems
}

/// Checks a state before the core saves it. Debug builds only: a release build never stops
/// a person's run for this list.
pub(crate) fn check_save(dir: &Path, st: &RunState) {
    if cfg!(debug_assertions)
        && let Some(steps) = state::step_ids(dir)
    {
        let problems = unlisted(&steps, st);
        assert!(
            problems.is_empty(),
            "The core saved an owner wait after planning that crates/adlc-core/src/owner_waits.rs does not list: {}. Add it to the list and to conformance/vectors/run-state/post-plan-owner-waits.jsonl, or do not ask after planning.",
            problems.join(", ")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    /// The post-plan owner-wait vectors (contract §7.2, "Owner waits after planning"). The
    /// allowed rows name every entry of the list, and no other, so a new entry needs a vector.
    #[test]
    fn post_plan_owner_wait_vectors() {
        let text =
            include_str!("../../../conformance/vectors/run-state/post-plan-owner-waits.jsonl");
        let mut named = BTreeSet::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let v: Value = serde_json::from_str(line).unwrap();
            let name = v["id"].as_str().unwrap();
            let allowed = v["expect"]["allowed"] == true;
            if v["kind"] == "question" {
                let sample = v["sample"].as_str().unwrap();
                assert_eq!(pattern(sample).is_some(), allowed, "{name}");
                if let Some(wanted) = v["pattern"].as_str() {
                    assert_eq!(pattern(sample), Some(wanted), "{name}");
                    named.insert(wanted.to_string());
                }
                continue;
            }
            let questions: Vec<Value> = v["questions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| json!({"id":id,"text":"Synthetic question.","options":["retry","stop"]}))
                .collect();
            let st: RunState = serde_json::from_value(json!({
                "run": "T-1",
                "request": "Synthetic request",
                "session": "s-1",
                "open": v["open"],
                "status": v["status"],
                "flail": {},
                "waiting_for": v["waitingFor"],
                "questions": questions,
                "answers": [],
            }))
            .unwrap();
            let steps: Vec<String> = serde_json::from_value(v["steps"].clone()).unwrap();
            assert_eq!(
                unlisted(&steps, &st).is_empty(),
                allowed,
                "{name}: {:?}",
                unlisted(&steps, &st)
            );
        }
        let listed: BTreeSet<String> = QUESTIONS
            .iter()
            .map(|(pattern, _)| (*pattern).to_string())
            .collect();
        assert_eq!(
            named, listed,
            "the vectors and the list name different owner questions"
        );
    }
}
