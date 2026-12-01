//! The human gate policy in a run (contract §12, "Repository `humanGates`").
//!
//! The policy is the second caller of the shared settlement loop. Its answers are
//! `by: policy`. It answers planner questions with their recommendation, retries a
//! handover once and approves a plan, only where the run base's effective table lets
//! the rules settle that gate. Every other question stays with a person.
use crate::{
    engine::Engine,
    git::Repo,
    refusal::Refusal,
    settle::{Choice, Failure, Settler},
    state::{self, AnswerBy, Question, RunState, RunStatus},
};
use adlc_signals::gates::Effective;
use serde_json::{Value, json};

/// The gate of planner questions.
pub(crate) const QUESTIONS: &str = "questions";
/// The gate of a handover to a person.
pub(crate) const HANDOVER: &str = "handover";
/// The approver of every policy decision in this version.
pub(crate) const APPROVER: &str = "rules";

/// The effective table of the run base, with the paths that the run changed.
pub(crate) struct Policy {
    table: Effective,
    changed: Vec<String>,
}

impl Policy {
    /// Reads the policy of the run's base commit: its `.adlc/config.json` and the policy
    /// file that it names, as the gate reads them. Never the working tree. `None` without
    /// a `humanGates` section, or when the base cannot be read: a person then decides.
    pub(crate) fn of_run(repo: &Repo, st: &RunState) -> Option<Self> {
        if st.eval {
            return None;
        }
        let base = crate::signals::trusted_run_base(repo, st).ok()??;
        let table = adlc_gate::policy::BasePolicy::read(&repo.top, &base, None)
            .ok()?
            .human_gates?;
        let diff = adlc_signals::diff_between(&repo.top, &base, "HEAD").ok()?;
        Some(Self {
            table,
            changed: diff.files.into_iter().map(|file| file.path).collect(),
        })
    }

    /// Whether the rules settle `gate` in this run.
    pub(crate) fn decides(&self, gate: &str) -> bool {
        self.table.by_policy(gate, &self.changed)
    }
}

/// The gate that decides `question`, when the policy can ever settle it.
pub(crate) fn gate(question: &str) -> Option<&'static str> {
    if crate::answer_choice::is_planner_question(question) {
        Some(QUESTIONS)
    } else if question.starts_with("handover-") {
        Some(HANDOVER)
    } else {
        None
    }
}

fn is_retry(text: &str) -> bool {
    matches!(text, "retry" | crate::second_opinion_step::ANOTHER_ROUND)
}

/// The decisions the policy made in this run, in order (contract §7.2, `status`).
pub(crate) fn decisions(repo: &Repo, st: &RunState) -> Vec<Value> {
    let log = std::fs::read_to_string(state::run_dir(&repo.common_dir, &st.run).join("log.jsonl"))
        .unwrap_or_default();
    let gates: Vec<(String, Value)> = log
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["event"] == "policy-decision")
        .filter_map(|event| {
            Some((
                event["question"].as_str()?.to_owned(),
                event["gate"].clone(),
            ))
        })
        .collect();
    st.answers
        .iter()
        .filter(|answer| answer.by == AnswerBy::Policy)
        .map(|answer| {
            let gate = gates
                .iter()
                .rev()
                .find(|(question, _)| *question == answer.question)
                .map_or(Value::Null, |(_, gate)| gate.clone());
            json!({"gate":gate,"question":answer.question,"answer":answer.text,"by":"policy","approver":APPROVER,"at":answer.at})
        })
        .collect()
}

/// One line per policy decision, for a notice or the finished reply.
pub(crate) fn summary(repo: &Repo, st: &RunState) -> Option<String> {
    let items: Vec<String> = decisions(repo, st)
        .iter()
        .map(|decision| {
            format!(
                "{} ({}): {}",
                decision["question"].as_str().unwrap_or_default(),
                decision["gate"].as_str().unwrap_or("unknown gate"),
                decision["answer"].as_str().unwrap_or_default()
            )
        })
        .collect();
    (!items.is_empty()).then(|| items.join("; "))
}

/// The "Decided without you" list of the finished reply: each policy decision, then each
/// away answer marked `person (away)`, in answer order. Away answers count as a person's.
/// `None` when the policy decided nothing, so a run without it keeps its reply.
pub(crate) fn without_you(repo: &Repo, st: &RunState) -> Option<String> {
    let policy = decisions(repo, st);
    if policy.is_empty() {
        return None;
    }
    let items: Vec<String> = st
        .answers
        .iter()
        .flat_map(|answer| match answer.by {
            AnswerBy::Policy => policy
                .iter()
                .filter(|decision| decision["question"] == answer.question.as_str())
                .map(|decision| {
                    format!(
                        "{} ({}, policy): {}",
                        answer.question,
                        decision["gate"].as_str().unwrap_or("unknown gate"),
                        answer.text
                    )
                })
                .collect(),
            AnswerBy::Away => vec![format!(
                "{} ({}, person (away)): {}",
                answer.question,
                gate(&answer.question).unwrap_or("unknown gate"),
                answer.text
            )],
            _ => vec![],
        })
        .collect();
    (!items.is_empty()).then(|| items.join("; "))
}

/// The notice of a reply after the policy settled a question.
pub(crate) fn notice(repo: &Repo, st: &RunState) -> Option<String> {
    summary(repo, st).map(|items| format!("Decided without you by the human gate policy: {items}."))
}

struct PolicySettler<'a> {
    engine: &'a Engine,
    policy: &'a Policy,
}

impl PolicySettler<'_> {
    fn log(
        &self,
        repo: &Repo,
        st: &RunState,
        gate: &str,
        q: &Question,
        answer: &str,
    ) -> Result<(), Refusal> {
        let at = st.answers.last().map_or(0, |a| a.at);
        state::append_log(
            &state::run_dir(&repo.common_dir, &st.run),
            &json!({"ts":at,"event":"policy-decision","gate":gate,"question":q.id,"answer":answer,"by":"policy","approver":APPROVER}),
        )
        .map_err(|_| {
            Refusal::new(
                "state-io",
                "Cannot log the policy decision.",
                "Make the run log writable, then retry.",
            )
        })
    }
}

impl Settler for PolicySettler<'_> {
    fn by(&self) -> AnswerBy {
        AnswerBy::Policy
    }

    fn choose(&mut self, repo: &Repo, st: &RunState, q: &Question) -> Choice {
        if q.id.starts_with("approval-") {
            return match crate::approve::policy_approvable(
                repo,
                st,
                &self.engine.table,
                self.policy,
            ) {
                Ok(Some(_)) => Choice::Approve,
                _ => Choice::Leave,
            };
        }
        match gate(&q.id) {
            Some(QUESTIONS) if self.policy.decides(QUESTIONS) => {
                // Only validated planner questions with a valid recommendation, as for away answers.
                let eligible = self.engine.eligible_away_questions(st, repo, None);
                match q.recommended.as_deref() {
                    Some(text)
                        if eligible.iter().any(|e| e.id == q.id)
                            && !text.trim().is_empty()
                            && (q.options.is_empty() || q.options.iter().any(|o| o == text)) =>
                    {
                        Choice::Answer {
                            policy: APPROVER,
                            text: text.into(),
                            cause: None,
                        }
                    }
                    _ => Choice::Leave,
                }
            }
            Some(HANDOVER) if self.policy.decides(HANDOVER) => {
                // One retry for each handover; then a person decides.
                let used = st
                    .answers
                    .iter()
                    .any(|a| a.by == AnswerBy::Policy && a.question == q.id && is_retry(&a.text));
                match ["retry", crate::second_opinion_step::ANOTHER_ROUND]
                    .into_iter()
                    .find(|option| q.options.iter().any(|o| o == option))
                {
                    Some(text) if !used => Choice::Answer {
                        policy: APPROVER,
                        text: text.into(),
                        cause: None,
                    },
                    _ => Choice::Leave,
                }
            }
            _ => Choice::Leave,
        }
    }

    fn approve(&mut self, repo: &Repo, st: &mut RunState, q: &Question) -> Result<(), Refusal> {
        let gates = crate::approve::approve_policy(repo, st, &self.engine.table, self.policy)?;
        self.log(repo, st, &gates.join(", "), q, "approve")
    }

    fn answered(
        &mut self,
        repo: &Repo,
        st: &mut RunState,
        q: &Question,
        _policy: &str,
        text: &str,
        _cause: Option<&'static str>,
    ) -> Result<(), Refusal> {
        let gate = gate(&q.id).unwrap_or("unknown");
        self.log(repo, st, gate, q, text)
    }

    fn stop(
        &mut self,
        _repo: &Repo,
        _st: &mut RunState,
        _q: &Question,
        _policy: &str,
        _reason: &str,
    ) {
        // The policy never stops a run; it leaves the question for a person.
    }

    fn fail(
        &mut self,
        repo: &Repo,
        st: &mut RunState,
        q: &Question,
        before: RunState,
        refusal: Refusal,
    ) -> Failure {
        // A failed policy decision never blocks a person: restore the question.
        *st = before;
        let _ = state::append_log(
            &state::run_dir(&repo.common_dir, &st.run),
            &json!({"ts":crate::engine::now_millis(),"event":"policy-skipped","question":q.id,"code":refusal.code,"message":refusal.message}),
        );
        Failure::Leave
    }

    fn limit(&mut self, _repo: &Repo, _st: &mut RunState, _q: &Question) {}
}

impl Engine {
    /// Settles the open questions that the human gate policy decides. Returns whether
    /// the state changed. Real runs only.
    pub(crate) fn settle_policy(&self, repo: &Repo, st: &mut RunState) -> bool {
        if st.eval
            || st.status != RunStatus::Open
            || !st
                .questions
                .iter()
                .any(|q| q.id.starts_with("approval-") || gate(&q.id).is_some())
        {
            return false;
        }
        let Some(policy) = Policy::of_run(repo, st) else {
            return false;
        };
        let before = st.answers.len();
        let mut settler = PolicySettler {
            engine: self,
            policy: &policy,
        };
        self.settle(repo, st, &mut settler);
        let changed = st.answers.len() != before;
        if changed && st.status == RunStatus::Open && st.questions.is_empty() {
            st.waiting_for = state::WaitingFor::Agent;
        }
        changed
    }
}

/// The reply to a request after the policy settled a question: step replies and
/// `status` are rebuilt from the settled state, with the policy notice.
pub(crate) fn settled_reply(
    op: &str,
    result: Result<Value, Refusal>,
    notice: Option<String>,
    status: impl FnOnce() -> Value,
    packet: impl FnOnce() -> Result<Value, Refusal>,
) -> Value {
    let mut reply = match result {
        Ok(_) if op == "status" => status(),
        Ok(_) if matches!(op, "next" | "done" | "answer") => {
            packet().unwrap_or_else(|refusal| refusal.to_json())
        }
        Ok(reply) => reply,
        Err(refusal) => refusal.to_json(),
    };
    if let Some(notice) = notice {
        let combined = reply["notice"]
            .as_str()
            .filter(|existing| !existing.is_empty())
            .map_or_else(|| notice.clone(), |existing| format!("{existing} {notice}"));
        reply["notice"] = json!(combined);
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Answer;

    fn answer(question: &str, text: &str, by: AnswerBy, at: u64) -> Answer {
        Answer {
            question: question.into(),
            text: text.into(),
            reply: None,
            by,
            at,
        }
    }

    #[test]
    fn decided_without_you_marks_away_answers_as_a_person() {
        let top = crate::testutil::temp_repo("decided-without-you");
        std::fs::write(top.join("README.md"), "Synthetic\n").unwrap();
        for args in [
            vec!["add", "--", "README.md"],
            vec!["commit", "-q", "-m", "Base"],
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(&top)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let engine = Engine::new(top.to_path_buf(), crate::steps::stubs());
        let started = engine
            .handle(&json!({"op":"start","session":"without-you","request":"Synthetic change"}));
        assert_eq!(started["ok"], true, "{started}");
        let repo = crate::git::discover(&top).unwrap();
        let mut st = state::load(&repo.common_dir, started["run"].as_str().unwrap()).unwrap();
        st.answers = vec![answer("D1", "Keep", AnswerBy::Away, 10)];
        // Without a policy decision there is no block, so the reply keeps its bytes.
        assert_eq!(without_you(&repo, &st), None);
        st.answers.push(answer("D2", "CSV", AnswerBy::Policy, 20));
        st.answers.push(answer("D3", "Short", AnswerBy::Owner, 30));
        state::append_log(
            &state::run_dir(&repo.common_dir, &st.run),
            &json!({"ts":20,"event":"policy-decision","gate":QUESTIONS,"question":"D2","answer":"CSV","by":"policy","approver":APPROVER}),
        )
        .unwrap();
        assert_eq!(
            without_you(&repo, &st).as_deref(),
            Some("D1 (questions, person (away)): Keep; D2 (questions, policy): CSV")
        );
    }
}
