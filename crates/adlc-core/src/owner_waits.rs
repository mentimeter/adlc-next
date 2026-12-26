//! The owner waits that the core may save after planning (contract §7.2, "Owner waits after
//! planning"). A step outside `plan`, `questions` and `plan-approval` comes after planning, in
//! every run. Each question and wait state that a run saves at such a step must match this
//! list. A debug build checks each save, so a test that makes the core ask something new after
//! planning fails until the list and its vectors name the new ask.
use crate::state::{self, Question, RunState, RunStatus, WaitingFor};
use adlc_packs::config::OnFailureSetting;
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

/// Where a run is, for the list: after planning, at the open step if the step list names it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct At<'a> {
    /// The open step, or none for a run past its last step.
    pub open: Option<&'a str>,
    /// The open step is a `plan-approval` step that a late signal added after the first one.
    pub reopened: bool,
}

/// Where a run with `steps` is at the open step `index`, or none during planning. A run is
/// after planning at a step outside [`PLANNING`], at a step after the first `plan-approval`
/// and past its last step.
pub(crate) fn at(steps: &[String], index: usize) -> Option<At<'_>> {
    let Some(open) = steps.get(index) else {
        return Some(At {
            open: None,
            reopened: false,
        });
    };
    let first_approval = steps.iter().position(|step| step == "plan-approval");
    let reopened = first_approval.is_some_and(|first| index > first);
    (after_planning(open) || reopened).then_some(At {
        open: Some(open),
        reopened: reopened && !after_planning(open),
    })
}

/// How a question id matches one entry of the list.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Match {
    /// `handover-` and the open step, or a step of the run when the open step is not known.
    Handover,
    /// `not-run-` and a step of [`NOT_RUN`], or a step that the signals want and the run's
    /// step table does not have. `premortem` is not one of them: the core never asks about it.
    NotRun,
    /// The id is this text.
    Exact(&'static str),
    /// The id starts with this text and has more after it.
    Prefix(&'static str),
    /// The id starts with the first text, ends with the second, and has more between them.
    Between(&'static str, &'static str),
    /// A planner question: `D` and a number.
    Planner,
    /// Only at a reopened `plan-approval` step: the inner rule.
    Reopened(&'static Match),
}

impl Match {
    fn matches(
        self,
        id: &str,
        steps: &[String],
        at: At<'_>,
        cause: Option<&str>,
        setting: OnFailureSetting,
    ) -> bool {
        match self {
            Self::Handover => {
                id.strip_prefix(crate::engine::HANDOVER_PREFIX)
                    .is_some_and(|step| match at.open {
                        Some(open) => {
                            step == open
                                || step == "build"
                                    && matches!(
                                        open,
                                        "static-checks" | "mutation" | "review" | "pull-request"
                                    )
                        }
                        None => steps.iter().any(|s| s == step),
                    })
                    && !(setting == OnFailureSetting::Flag
                        && cause.is_some_and(crate::engine::handover::check_cause))
            }
            Self::NotRun => id.strip_prefix("not-run-").is_some_and(|step| {
                NOT_RUN.contains(&step)
                    || step != "premortem"
                        && adlc_signals::steps::ORDER.contains(&step)
                        && !steps.iter().any(|s| s == step)
            }),
            Self::Exact(text) => id == text,
            Self::Prefix(prefix) => id.len() > prefix.len() && id.starts_with(prefix),
            Self::Between(start, end) => {
                id.len() > start.len() + end.len() && id.starts_with(start) && id.ends_with(end)
            }
            Self::Planner => crate::answer_choice::is_planner_question(id),
            Self::Reopened(rule) => at.reopened && rule.matches(id, steps, at, cause, setting),
        }
    }
}

/// The owner questions that the core may save after planning, by the pattern that the
/// vectors name.
pub(crate) const QUESTIONS: &[(&str, Match)] = &[
    // The handover at the open step: after the tries, for an immediate cause, after setup
    // refusals or after spent reminders. `handover-build` stays open while the safe steps
    // after `build` run (contract §6, "Build failure: fix or continue").
    ("handover-<step>", Match::Handover),
    // A step that could not run, such as review without a provider key, or a step that the
    // run's step table does not have.
    ("not-run-<step>", Match::NotRun),
    // An advisory that blocks the run.
    (
        "advisory-<id>",
        Match::Prefix(crate::advisory_step::QUESTION_PREFIX),
    ),
    // Targets of a measurement outside the approved plan. It comes before the entry of a
    // failed measurement, whose prefix it shares.
    (
        "measure-<pack>.<practice>.targets",
        Match::Between(
            crate::measure_step::QUESTION_PREFIX,
            crate::measure_step::TARGETS_SUFFIX,
        ),
    ),
    // A measurement that failed or could not finish.
    (
        "measure-<pack>.<practice>",
        Match::Prefix(crate::measure_step::QUESTION_PREFIX),
    ),
    // A plan approval that a lapsed policy decision or a late signal opens again.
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
    // At a reopened approval, after the owner chose `change`, the planner can ask its
    // planning questions again.
    ("link-<id>", Match::Reopened(&Match::Prefix("link-"))),
    ("named-issue", Match::Reopened(&Match::Exact("named-issue"))),
    (
        "pr-description",
        Match::Reopened(&Match::Exact("pr-description")),
    ),
    (
        "test-command",
        Match::Reopened(&Match::Exact("test-command")),
    ),
];

/// The wait states that a run may save after planning.
pub(crate) const STATES: &[WaitingFor] = &[WaitingFor::Agent, WaitingFor::Owner];

/// The pattern of the list entry that `id` matches in a run with `steps` at `at`, if any.
/// With `cause` and `setting`, a `handover-<step>` for a failed check is refused under `flag`.
pub(crate) fn pattern(
    id: &str,
    steps: &[String],
    at: At<'_>,
    cause: Option<&str>,
    setting: OnFailureSetting,
) -> Option<&'static str> {
    QUESTIONS
        .iter()
        .find(|(_, rule)| rule.matches(id, steps, at, cause, setting))
        .map(|(pattern, _)| *pattern)
}

/// Whether step `step` comes after planning, by its name. A reopened `plan-approval` step is a
/// planning step here: [`at`] also knows its place in the run.
pub(crate) fn after_planning(step: &str) -> bool {
    !PLANNING.contains(&step)
}

/// The problems of a run state with `steps`: each question in `questions` and the wait state
/// that the list does not name. Empty during planning and for a stopped run.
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
    match at(steps, st.open) {
        Some(at) => unlisted_at(at, steps, st, questions, wait, None, OnFailureSetting::Flag),
        None => Vec::new(),
    }
}

/// [`unlisted_with`] at `at`.
fn unlisted_at(
    at: At<'_>,
    steps: &[String],
    st: &RunState,
    questions: &[Question],
    wait: bool,
    cause: Option<&str>,
    setting: OnFailureSetting,
) -> Vec<String> {
    if st.status == RunStatus::Stopped {
        return Vec::new();
    }
    let mut problems: Vec<String> = questions
        .iter()
        .filter(|q| pattern(&q.id, steps, at, cause, setting).is_none())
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
/// does. It knows only the open step, so it checks only at a step outside [`PLANNING`]. The
/// save checks the question again with the run's whole step list.
pub(crate) fn check_handover(
    step: &str,
    st: &RunState,
    question: &Question,
    cause: Option<&str>,
    setting: OnFailureSetting,
) {
    if cfg!(debug_assertions) && after_planning(step) {
        // Every new handover names what the owner is needed for (contract §7.2, "Rules for
        // `done`: the automatic retry"). A saved one from before the field may have none.
        assert!(
            question.need.is_some(),
            "The core opened `{}` after planning with no need. Open it through Engine::open_handover_with with the need that only the owner can meet, or give the agent a new round.",
            question.id
        );
        let steps = [step.to_string()];
        let at = At {
            open: Some(step),
            reopened: false,
        };
        assert_listed(&unlisted_at(
            at,
            &steps,
            st,
            std::slice::from_ref(question),
            true,
            cause,
            setting,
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
/// A `state.json` that is not a regular file counts as no saved state, so all of it counts.
pub(crate) fn check_save(dir: &Path, st: &RunState) {
    if cfg!(debug_assertions)
        && let Some(steps) = state::step_ids(dir)
    {
        assert_listed(&added_problems(dir, &steps, st));
    }
}

/// The problems of what a save of `st` in `dir` adds (see [`check_save`]).
fn added_problems(dir: &Path, steps: &[String], st: &RunState) -> Vec<String> {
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
    unlisted_with(steps, st, &added, wait)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    /// A run state at `open` with the questions `ids`.
    fn run_state(open: &Value, status: &Value, waiting: &Value, ids: &[&str]) -> RunState {
        let questions: Vec<Value> = ids
            .iter()
            .map(|id| json!({"id":id,"text":"Synthetic question.","options":["retry","stop"]}))
            .collect();
        serde_json::from_value(json!({
            "run": "T-1",
            "request": "Synthetic request",
            "session": "s-1",
            "open": open,
            "status": status,
            "flail": {},
            "waiting_for": waiting,
            "questions": questions,
            "answers": [],
        }))
        .unwrap()
    }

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
                // Without `open`, the row is at a step after planning that the row does not name.
                let place = match v["open"].as_u64() {
                    Some(open) => at(&steps, usize::try_from(open).unwrap())
                        .unwrap_or_else(|| panic!("{name}: the row is in planning")),
                    None => At {
                        open: None,
                        reopened: false,
                    },
                };
                let cause = v["cause"].as_str();
                let setting = match v["setting"].as_str() {
                    Some("ask") => OnFailureSetting::Ask,
                    _ => OnFailureSetting::Flag,
                };
                assert_eq!(
                    pattern(sample, &steps, place, cause, setting).is_some(),
                    allowed,
                    "{name}"
                );
                if let Some(wanted) = v["pattern"].as_str() {
                    assert_eq!(
                        pattern(sample, &steps, place, cause, setting),
                        Some(wanted),
                        "{name}"
                    );
                    if v["setting"].as_str().is_none_or(|setting| setting != "ask") {
                        named.insert(wanted.to_string());
                    }
                }
                continue;
            }
            let ids: Vec<&str> = v["questions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_str().unwrap())
                .collect();
            let st = run_state(&v["open"], &v["status"], &v["waitingFor"], &ids);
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

    /// The check at each save of a debug build: it reads the run's step list and the saved
    /// state from the run folder, and fails only for what the save adds.
    #[test]
    fn a_save_fails_only_for_what_it_adds_after_planning() {
        // (name, the saved state.json, the new wait state, the new question ids, fails)
        /// The saved wait state and question ids, or none for a `state.json` that is not a file.
        type Saved = Option<(&'static str, &'static [&'static str])>;
        let rows: [(&str, Saved, &str, &[&str], bool); 6] = [
            (
                "new unlisted id at build",
                Some(("owner", &[])),
                "owner",
                &["review-choice"],
                true,
            ),
            (
                "the same id already saved",
                Some(("owner", &["review-choice"])),
                "owner",
                &["review-choice"],
                false,
            ),
            (
                "a listed id",
                Some(("agent", &[])),
                "owner",
                &["handover-build"],
                false,
            ),
            ("a ci wait", Some(("agent", &[])), "ci", &[], true),
            (
                "the same ci wait already saved",
                Some(("ci", &[])),
                "ci",
                &[],
                false,
            ),
            // A state.json that is not a regular file is no saved state: all of the state counts.
            (
                "state.json is not a regular file",
                None,
                "owner",
                &["review-choice"],
                true,
            ),
        ];
        for (name, saved, waiting, ids, fails) in rows {
            let dir = crate::testutil::Scratch::temp("owner-waits-save");
            std::fs::write(
                dir.join("step-table.json"),
                json!({"steps":["plan","questions","plan-approval","build"]}).to_string(),
            )
            .unwrap();
            let open = json!(3);
            let status = json!("open");
            match saved {
                Some((wait, saved_ids)) => {
                    let old = run_state(&open, &status, &json!(wait), saved_ids);
                    std::fs::write(dir.join("state.json"), serde_json::to_vec(&old).unwrap())
                        .unwrap();
                }
                None => {
                    // The folder holds the same ids, but it is not a file that the check reads.
                    std::fs::create_dir(dir.join("state.json")).unwrap();
                }
            }
            let st = run_state(&open, &status, &json!(waiting), ids);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                check_save(&dir, &st);
            }));
            assert_eq!(result.is_err(), fails, "{name}");
        }
    }
}
