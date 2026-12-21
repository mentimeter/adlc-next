//! Recommended answers in planning (contract §7.2, "Recommended answers"). In a run with a
//! `plan-approval` step and the `default` question level, the owner sees the plan and its open
//! choices together, once. At the `questions` step the core takes the planner's recommendation
//! of each open planner question. The planner links the answers to the plan. The plan approval
//! then shows each choice with its recommendation selected. The owner's approval accepts them.
//! Another option replaces the answer, and the planner revises the plan for one more, final
//! approval.
use crate::{
    engine::{Engine, now_millis},
    git::Repo,
    refusal::Refusal,
    remote_run::one_line,
    settings::{QuestionsLevel, Settings},
    state::{self, AnswerBy, RunState, RunStatus},
};
use serde_json::{Value, json};

/// What the agent does when the owner chooses another option for a recommended answer.
pub(crate) const CHANGE: &str = "If the owner chooses another option for a recommended answer, call answer with the question id as question and that option as text. Then dispatch the planner as the packet says.";

/// The most planning choices that the approval prompt shows as fields. The prompt has at most
/// four questions, and the approval question is one of them.
const MAX_FIELDS: usize = 3;

impl Engine {
    /// Takes the recommendation of each open planner question that qualifies, with
    /// `by: recommended`. Returns whether the state changed.
    ///
    /// A question qualifies as for away answers. The planner's checked `questions.json` lists
    /// it with a recommendation. The agent did not ask it. The core takes answers only in a
    /// real run at `questions`, when a `plan-approval` step comes later, and when the run's
    /// question level is `default`. In the change round after the owner's other options, it
    /// also takes a question that the planner's revision adds at `plan-approval`. [`skipped`] lists the runs that keep their questions for
    /// the owner or for another rule. An answer that fails stays open for the owner.
    pub(crate) fn take_recommended_answers(&self, repo: &Repo, st: &mut RunState) -> bool {
        if st.eval || st.status != RunStatus::Open || st.questions.is_empty() {
            return false;
        }
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let steps = state::step_ids(&dir).unwrap_or_default();
        let approval_later = steps
            .iter()
            .skip(st.open + 1)
            .any(|step| step == "plan-approval");
        // In the change round after the owner's other options, a question that the planner's
        // revision adds gets its recommendation at once. The next approval shows it as final,
        // so the owner does not wake a third time.
        let revision = steps
            .get(st.open)
            .is_some_and(|step| step == "plan-approval")
            && !st.recommended_changes.is_empty();
        if !(approval_later || revision) || skipped(repo, st, &dir) {
            return false;
        }
        let mut changed = false;
        let at: &[&str] = if revision {
            &["plan-approval"]
        } else {
            &["questions"]
        };
        for question in self.eligible_planner_questions(st, repo, &[], at) {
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
            if state::append_log(
                &dir,
                &json!({"ts":now_millis(),"event":"recommended-answer","question":question.id,"answer":text}),
            )
            .is_err()
            {
                // An answer that the log does not record stays open for the owner.
                Self::restore_after_failed_answer(st, repo, before);
                continue;
            }
            changed = true;
        }
        changed
    }
}

/// Whether the run keeps its planner questions for the owner, or for another rule that
/// answers them:
/// - the run base has a `humanGates` section, or it allows proxy answers;
/// - the run is retroactive, so a GitHub approval can settle its plan approval;
/// - the personal settings cannot be read, or away answers are on;
/// - the run's question level is not `default`, also for one run in the owner's words;
/// - express approval or team review can decide the plan approval without the owner.
fn skipped(repo: &Repo, st: &RunState, dir: &std::path::Path) -> bool {
    if crate::human_gates::Policy::of_run(repo, st).is_some()
        || crate::proxy_answer::allowed_by_base(repo, st)
        || st.retroactive.is_some()
    {
        return true;
    }
    let Ok(settings) = Settings::load_for_state(false, dir) else {
        return true;
    };
    settings.owner_away != "off"
        || settings.questions_level != QuestionsLevel::Default
        || settings.approval_express
        || !settings
            .team_review(repo, st)
            .is_ok_and(|review| !review.team)
}

/// The refusal of an owner answer that would replace a recommended answer after the owner
/// already changed the plan once for them.
pub(crate) fn final_refusal(id: &str) -> Refusal {
    Refusal::new(
        "recommended-answer-final",
        format!(
            "The recommended answer of `{id}` is final. The owner already chose other options once, and the plan changed for them."
        ),
        "Approve the plan, or choose change at the approval request and say what to change.",
    )
}

/// The recommended answers that the owner can still change.
fn open_answers(st: &RunState) -> Vec<&state::Answer> {
    if st.recommended_frozen {
        return Vec::new();
    }
    st.answers
        .iter()
        .filter(|a| a.by == AnswerBy::Recommended)
        .collect()
}

/// The choices that the core took from the planner's recommendations, as the plan approval
/// lists them. Empty when there are none. After the owner changed the plan once for them, the
/// list says that they are final.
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
            let others = if others.is_empty() || st.recommended_frozen {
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
    let intro = if st.recommended_frozen {
        "The planner recommended these answers, and the plan above uses them. They are final. Approve the plan to accept them.".to_string()
    } else {
        format!(
            "The planner recommended these answers, and the plan above uses them. Approve the plan to accept them. To choose another option, reply with the question id and the option, such as `{} <option>`. Then the planner changes the plan, and you approve it one more time.",
            open_answers(st)
                .first()
                .map_or("D1", |a| a.question.as_str())
        )
    };
    format!(
        "\n\n#### Recommended answers\n{intro}\n{}",
        lines.join("\n")
    )
}

/// Whether the owner can still change a recommended answer at the approval.
pub(crate) fn changeable(st: &RunState) -> bool {
    !open_answers(st).is_empty()
}

/// The approval's additional owner decisions, with the selected option first. Only a choice
/// of two to four options gets a field, and at most [`MAX_FIELDS`] of them. The other choices
/// stay in the approval text.
pub(crate) fn asks(st: &RunState) -> Vec<Value> {
    open_answers(st)
        .into_iter()
        .filter_map(|a| {
            let q = st.planning_questions.get(&a.question)?;
            if q.multiple || !(2..=4).contains(&q.options.len()) {
                return None;
            }
            let effect = |label: &str| {
                q.options
                    .iter()
                    .position(|option| option == label)
                    .and_then(|i| q.effects.get(i))
                    .map_or(String::new(), |effect| format!(" {effect}"))
            };
            let mut shown = q.clone();
            shown.text = format!(
                "{} Keep the selected option to accept it.",
                one_line(&q.text)
            );
            shown.options = std::iter::once(a.text.clone())
                .chain(q.options.iter().filter(|o| **o != a.text).cloned())
                .collect();
            shown.effects = shown
                .options
                .iter()
                .map(|label| {
                    if *label == a.text {
                        format!("Selected. The plan uses it.{}", effect(label))
                    } else {
                        format!("The planner changes the plan for it.{}", effect(label))
                    }
                })
                .collect();
            shown.recommended = Some(a.text.clone());
            shown.reason = None;
            Some(crate::engine::owner_ask::question(&shown))
        })
        .take(MAX_FIELDS)
        .collect()
}

/// The owner's other options in the fields of an approval prompt: each question id with the
/// option that differs from its recommended answer. `picks` holds one pick for each field,
/// in the order of the fields. An empty pick keeps the selected option.
pub(crate) fn changed_fields(fields: &[Value], picks: &[&str]) -> Vec<(String, String)> {
    fields
        .iter()
        .zip(picks)
        .filter_map(|(field, pick)| {
            let selected = field["options"][0]["label"].as_str()?;
            let id = field["header"].as_str()?;
            (!pick.is_empty() && *pick != selected).then(|| (id.to_string(), pick.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;
    use crate::testutil::git;

    /// A retroactive run takes no recommendation: a GitHub approval can settle its plan
    /// approval. The other exclusions have rows in the planning table of the integration
    /// tests; a retroactive run needs commits made before the run.
    #[test]
    fn a_retroactive_run_takes_no_recommendation() {
        let top = crate::testutil::temp_repo("recommended-retroactive");
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"signing":{"mode":"unsigned"}}).to_string(),
        )
        .unwrap();
        git(&top, &["add", "--", ".adlc/config.json"]).unwrap();
        git(&top, &["commit", "-q", "-m", "Base"]).unwrap();
        let engine = Engine::new(top.to_path_buf(), crate::steps::stubs());
        let started = engine
            .handle(&json!({"op":"start","session":"recommended","request":"Synthetic change"}));
        assert_eq!(started["ok"], true, "{started}");
        let repo = crate::git::discover(&top).unwrap();
        let mut st = state::load(&repo.common_dir, started["run"].as_str().unwrap()).unwrap();
        let dir = state::run_dir(&repo.common_dir, &st.run);
        for (retroactive, wanted) in [
            (None, false),
            (Some(json!({"intent":{"source":"none"}})), true),
        ] {
            st.retroactive = retroactive;
            assert_eq!(skipped(&repo, &st, &dir), wanted, "{:?}", st.retroactive);
        }
    }
}
