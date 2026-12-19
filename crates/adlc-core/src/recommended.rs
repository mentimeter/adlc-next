//! Recommended answers in planning (contract §7.2, "Recommended answers"). In a run with a
//! `plan-approval` step, the owner sees the plan and its open choices together, once. At the
//! `questions` step the core takes the planner's recommendation of each open planner question.
//! The planner links the answers to the plan. The plan approval then shows each choice with its
//! recommendation selected. The owner's approval accepts them. Another option replaces the
//! answer, and the planner revises the plan for one more approval.
use crate::{
    engine::{Engine, now_millis},
    git::Repo,
    remote_run::one_line,
    state::{self, AnswerBy, RunState, RunStatus},
};
use serde_json::json;

/// What the agent does when the owner chooses another option for a recommended answer.
pub(crate) const CHANGE: &str = "If the owner chooses another option for a recommended answer, call answer with the question id as question and that option as text. Then dispatch the planner as the packet says.";

impl Engine {
    /// Takes the recommendation of each open planner question that qualifies, with
    /// `by: recommended`. Real runs only, at the `questions` step, when a `plan-approval` step
    /// comes later. A question qualifies as for away answers: the planner's checked
    /// `questions.json` lists it with a recommendation, and the agent did not ask it. A run
    /// that the human gate policy, away answers or proxy answers settle keeps the question for
    /// them, and so does the owner's `questions.atApproval` off. An answer that fails stays
    /// open for the owner. Returns whether the state changed.
    pub(crate) fn take_recommended_answers(&self, repo: &Repo, st: &mut RunState) -> bool {
        if st.eval || st.status != RunStatus::Open || st.questions.is_empty() {
            return false;
        }
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let approval_later = state::step_ids(&dir).is_some_and(|steps| {
            steps
                .iter()
                .skip(st.open + 1)
                .any(|step| step == "plan-approval")
        });
        if !approval_later
            || crate::human_gates::Policy::of_run(repo, st).is_some()
            || crate::proxy_answer::allowed_by_base(repo, st)
            || !crate::settings::Settings::load()
                .is_ok_and(|s| s.at_approval && s.owner_away == "off")
        {
            return false;
        }
        let mut changed = false;
        for question in self.eligible_away_questions(st, repo, &[]) {
            let Some(index) = st.questions.iter().position(|q| q.id == question.id) else {
                continue;
            };
            let Some(text) = question.recommended.as_deref() else {
                continue;
            };
            let before = st.clone();
            if self
                .record_owner_answer(st, repo, index, text, AnswerBy::Recommended)
                .is_err()
            {
                Self::restore_after_failed_answer(st, repo, before);
                continue;
            }
            changed = true;
            let _ = state::append_log(
                &dir,
                &json!({"ts":now_millis(),"event":"recommended-answer","question":question.id,"answer":text}),
            );
        }
        changed
    }
}

/// The choices that the core took from the planner's recommendations, as the plan approval
/// lists them. Empty when there are none.
pub(crate) fn notice(st: &RunState) -> String {
    let lines: Vec<String> = st
        .answers
        .iter()
        .filter(|a| a.by == AnswerBy::Recommended)
        .map(|a| {
            let others: Vec<String> = st
                .planning_questions
                .get(&a.question)
                .map(|q| {
                    q.options
                        .iter()
                        .filter(|option| **option != a.text)
                        .map(|option| format!("`{}`", one_line(option)))
                        .collect()
                })
                .unwrap_or_default();
            let others = if others.is_empty() {
                String::new()
            } else {
                format!(" Other options: {}.", others.join(", "))
            };
            format!(
                "- {}: `{}` is selected.{others}",
                a.question,
                one_line(&a.text)
            )
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "\n\n#### Recommended answers\nThe planner recommended these answers, and the plan above uses them. Approve the plan to accept them. To choose another option, reply with the question id and the option, such as `{} {}`. Then the planner changes the plan, and you approve it one more time.\n{}",
        st.answers
            .iter()
            .find(|a| a.by == AnswerBy::Recommended)
            .map_or("D1", |a| a.question.as_str()),
        "<option>",
        lines.join("\n")
    )
}

/// Whether the run has an answer that the core took from a recommendation.
pub(crate) fn any(st: &RunState) -> bool {
    st.answers.iter().any(|a| a.by == AnswerBy::Recommended)
}
