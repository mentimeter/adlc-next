//! The settlement loop that eval mode (§7.5) and the human gate policy (§12) share.
//!
//! A settler chooses what to do with each open owner question. The loop records
//! answers through the owner-answer path, with the settler's `by`, and asks the
//! settler to approve, stop or leave a question for a person.
use crate::{
    engine::Engine,
    git::Repo,
    refusal::Refusal,
    state::{AnswerBy, Question, RunState},
};

/// The most answers that one request settles.
pub(crate) const LIMIT: usize = 128;

/// What a settler does with one open question.
pub(crate) enum Choice {
    /// Record `text` as the answer. `policy` names the rule that chose it.
    Answer {
        policy: &'static str,
        text: String,
        cause: Option<&'static str>,
    },
    /// Approve the open plan.
    Approve,
    /// End the run.
    Stop {
        policy: &'static str,
        reason: String,
    },
    /// Settle nothing more in this request; a later request continues.
    Defer,
    /// Leave this question for a person.
    Leave,
}

/// What the loop does after a refusal during settlement.
pub(crate) enum Failure {
    /// Return this refusal and settle no more.
    Stop(Refusal),
    /// Leave the question for a person and go on.
    Leave,
}

/// One caller of the shared loop.
pub(crate) trait Settler {
    /// Who the recorded answers are by.
    fn by(&self) -> AnswerBy;
    /// Runs at the start of each turn of the loop, before `choose`. A settler clears
    /// what it kept about the question of the previous turn here.
    fn turn(&mut self) {}
    fn choose(&mut self, repo: &Repo, st: &RunState, q: &Question) -> Choice;
    fn approve(&mut self, repo: &Repo, st: &mut RunState, q: &Question) -> Result<(), Refusal>;
    /// Counts an answer that the owner-answer path recorded.
    fn count(&mut self, _st: &mut RunState, _q: &Question, _policy: &str) {}
    /// Runs after an answer is recorded: waivers, stops and logs.
    fn answered(
        &mut self,
        repo: &Repo,
        st: &mut RunState,
        q: &Question,
        policy: &str,
        text: &str,
        cause: Option<&'static str>,
    ) -> Result<(), Refusal>;
    fn stop(&mut self, repo: &Repo, st: &mut RunState, q: &Question, policy: &str, reason: &str);
    /// Handles a refusal. `before` is the state before this question.
    fn fail(
        &mut self,
        repo: &Repo,
        st: &mut RunState,
        q: &Question,
        before: RunState,
        refusal: Refusal,
    ) -> Failure;
    /// Runs when the loop reached [`LIMIT`] with `q` still open.
    fn limit(&mut self, repo: &Repo, st: &mut RunState, q: &Question);
}

impl Engine {
    /// Settles the open questions with `settler`. Returns whether the state
    /// changed and the refusal that ended the settlement, if any.
    pub(crate) fn settle(
        &self,
        repo: &Repo,
        st: &mut RunState,
        settler: &mut dyn Settler,
    ) -> (bool, Option<Refusal>) {
        let mut changed = false;
        let mut error = None;
        let mut left: Vec<String> = Vec::new();
        let next = |st: &RunState, left: &[String]| {
            st.questions
                .iter()
                .position(|q| !left.contains(&q.id))
                .map(|index| (index, st.questions[index].clone()))
        };
        // An answer may expose another owner moment. Never let a faulty step
        // keep the process in this loop.
        for _ in 0..LIMIT {
            let Some((index, q)) = next(st, &left) else {
                break;
            };
            if crate::agent_question::marked(st, &q) {
                left.push(q.id);
                continue;
            }
            let before = st.clone();
            settler.turn();
            let settled = match settler.choose(repo, st, &q) {
                Choice::Defer => return (true, None),
                Choice::Leave => {
                    left.push(q.id);
                    continue;
                }
                Choice::Approve => settler.approve(repo, st, &q),
                Choice::Stop { policy, reason } => {
                    settler.stop(repo, st, &q, policy, &reason);
                    Ok(())
                }
                Choice::Answer {
                    policy,
                    text,
                    cause,
                } => (|| {
                    let count = st.answers.len();
                    let recorded = self.record_owner_answer(st, repo, index, &text, settler.by());
                    if st.answers.len() > count {
                        settler.count(st, &q, policy);
                    }
                    recorded?;
                    settler.answered(repo, st, &q, policy, &text, cause)
                })(),
            };
            changed = true;
            if let Err(refusal) = settled {
                match settler.fail(repo, st, &q, before, refusal) {
                    Failure::Stop(refusal) => {
                        error = Some(refusal);
                        break;
                    }
                    Failure::Leave => left.push(q.id),
                }
            }
        }
        if let Some((_, q)) = next(st, &left) {
            settler.limit(repo, st, &q);
        }
        (changed, error)
    }
}
