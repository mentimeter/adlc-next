//! The owner waits that the core may save after planning (contract §7.2, "Owner waits after
//! planning"). A step outside `plan`, `questions` and `plan-approval` comes after planning, in
//! every run. Each question and wait state that a run saves at such a step must match this
//! list. A debug build checks each save, so a test that makes the core ask something new after
//! planning fails until the list and its vectors name the new ask.
use crate::state::{self, Question, RunState, RunStatus, WaitingFor};
use std::path::Path;

/// The steps of planning. Every other step comes after planning.
pub(crate) const PLANNING: &[&str] = &["plan", "questions", "plan-approval"];

/// The steps that can ask the owner whether to go on without them.
pub(crate) const NOT_RUN: &[&str] = &[
    "test-first",
    "base-proof",
    "build",
    "static-checks",
    "removal-check",
    "advisory-check",
    "mutation",
    "review",
    "second-opinion",
    "visual-check",
];

/// How a question id matches one entry of the list.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Match {
    /// `handover-` and a step of the run.
    Handover,
    /// `not-run-` and a step of [`NOT_RUN`], or a step that the signals want and the run's
    /// step table does not have.
    NotRun,
    /// The id is this text.
    Exact(&'static str),
    /// The id starts with this text and has more after it.
    Prefix(&'static str),
    /// A planner question: `D` and a number.
    Planner,
}

impl Match {
    fn matches(self, id: &str, steps: &[String]) -> bool {
        match self {
            Self::Handover => id
                .strip_prefix(crate::engine::HANDOVER_PREFIX)
                .is_some_and(|step| steps.iter().any(|s| s == step)),
            Self::NotRun => id.strip_prefix("not-run-").is_some_and(|step| {
                NOT_RUN.contains(&step)
                    || adlc_signals::steps::ORDER.contains(&step)
                        && !steps.iter().any(|s| s == step)
            }),
            Self::Exact(text) => id == text,
            Self::Prefix(prefix) => id.len() > prefix.len() && id.starts_with(prefix),
            Self::Planner => crate::answer_choice::is_planner_question(id),
        }
    }
}

/// The owner questions that the core may save after planning, by the pattern that the
/// vectors name.
pub(crate) const QUESTIONS: &[(&str, Match)] = &[
    // The handover at a step of the run: after the tries, for an immediate cause, after
    // setup refusals or after spent reminders.
    ("handover-<step>", Match::Handover),
    // A step that could not run, such as review without a provider key, or a step that the
    // run's step table does not have.
    ("not-run-<step>", Match::NotRun),
    // An advisory that blocks the run.
    (
        "advisory-<id>",
        Match::Prefix(crate::advisory_step::QUESTION_PREFIX),
    ),
    // A plan approval that a lapsed policy decision reopens.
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
pub(crate) const STATES: &[WaitingFor] = &[WaitingFor::Agent, WaitingFor::Owner];

/// The pattern of the list entry that `id` matches in a run with `steps`, if any.
pub(crate) fn pattern(id: &str, steps: &[String]) -> Option<&'static str> {
    QUESTIONS
        .iter()
        .find(|(_, rule)| rule.matches(id, steps))
        .map(|(pattern, _)| *pattern)
}

/// Whether step `step` comes after planning.
pub(crate) fn after_planning(step: &str) -> bool {
    !PLANNING.contains(&step)
}

/// The problems of a run state with `steps`: each question in `questions` and the wait state
/// that the list does not name. Empty at a planning step and for a stopped run. Also empty when
/// `steps` does not reach the open step, such as a damaged step table: then the open step is
/// not known. [`check_handover`] still checks a handover there, with the true step.
pub(crate) fn unlisted(steps: &[String], st: &RunState, questions: &[Question]) -> Vec<String> {
    unlisted_with(steps, st, questions, true)
}

/// [`unlisted`], with the wait state only if `wait`.
fn unlisted_with(
    steps: &[String],
    st: &RunState,
    questions: &[Question],
    wait: bool,
) -> Vec<String> {
    match steps.get(st.open) {
        Some(open) => unlisted_at(open, steps, st, questions, wait),
        None => Vec::new(),
    }
}

/// [`unlisted_with`] at the open step `open`.
fn unlisted_at(
    open: &str,
    steps: &[String],
    st: &RunState,
    questions: &[Question],
    wait: bool,
) -> Vec<String> {
    if st.status == RunStatus::Stopped || !after_planning(open) {
        return Vec::new();
    }
    let mut problems: Vec<String> = questions
        .iter()
        .filter(|q| pattern(&q.id, steps).is_none())
        .map(|q| format!("question `{}`", q.id))
        .collect();
    if wait && !STATES.contains(&st.waiting_for) {
        problems.push(format!("wait state `{:?}`", st.waiting_for));
    }
    problems
}

/// Checks the questions that the core is about to ask, or a state before the core saves it.
/// Debug builds only: a release build never stops a person's run for this list.
pub(crate) fn check(dir: &Path, st: &RunState, questions: &[Question]) {
    if cfg!(debug_assertions)
        && let Some(steps) = state::step_ids(dir)
    {
        assert_listed(&unlisted(&steps, st, questions));
    }
}

/// Checks a handover question at the open step `step` before the core asks it, as [`check`]
/// does.
pub(crate) fn check_handover(step: &str, st: &RunState, question: &Question) {
    if cfg!(debug_assertions) {
        let steps = [step.to_string()];
        assert_listed(&unlisted_at(
            step,
            &steps,
            st,
            std::slice::from_ref(question),
            true,
        ));
    }
}

fn assert_listed(problems: &[String]) {
    assert!(
        problems.is_empty(),
        "The core asked the owner after planning in a way that crates/adlc-core/src/owner_waits.rs does not list: {}. Add it to the list and to conformance/vectors/run-state/post-plan-owner-waits.jsonl, or do not ask after planning.",
        problems.join(", ")
    );
}

/// Checks a state before the core saves it, as [`check`] does. Only what the save adds counts:
/// a question whose id the saved state does not have, and a wait state that differs from the
/// saved one. So a later save of a test fixture state does not fail for what the fixture wrote.
pub(crate) fn check_save(dir: &Path, st: &RunState) {
    if !cfg!(debug_assertions) {
        return;
    }
    let Some(steps) = state::step_ids(dir) else {
        return;
    };
    // Only a regular file: a test can put a pipe in its place.
    let saved: Option<RunState> = crate::writer::saved_state(&dir.join("state.json"))
        .and_then(|value| serde_json::from_value(value).ok());
    let added: Vec<Question> = st
        .questions
        .iter()
        .filter(|q| {
            saved
                .as_ref()
                .is_none_or(|saved| saved.questions.iter().all(|old| old.id != q.id))
        })
        .cloned()
        .collect();
    let wait = saved.is_none_or(|saved| saved.waiting_for != st.waiting_for);
    assert_listed(&unlisted_with(&steps, st, &added, wait));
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
            let steps: Vec<String> = serde_json::from_value(v["steps"].clone()).unwrap();
            if v["kind"] == "question" {
                let sample = v["sample"].as_str().unwrap();
                assert_eq!(pattern(sample, &steps).is_some(), allowed, "{name}");
                if let Some(wanted) = v["pattern"].as_str() {
                    assert_eq!(pattern(sample, &steps), Some(wanted), "{name}");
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
            let problems = unlisted(&steps, &st, &st.questions);
            assert_eq!(problems.is_empty(), allowed, "{name}: {problems:?}");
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
