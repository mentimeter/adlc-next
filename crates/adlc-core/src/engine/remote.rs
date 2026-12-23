//! A confirmed remote answer or retry (contract §7.2, "Remote run actions").
//!
//! The owner clicked the core's page in a chat that may not hold the run. The
//! answer goes through the `answer` op's state checks and its `record_answer`
//! path, but the run keeps its holder: nothing here adopts the run. Away answers
//! are off (checked by the caller), so none are taken here. Test-command
//! recovery and the harness report stay with the holder's next call.
use super::{Engine, log_refused_before_save, notifier};
use crate::git::Repo;
use crate::refusal::Refusal;
use crate::state::{self, RunState};
use serde_json::{Map, Value, json};

impl Engine {
    /// Records `text` for the open `question` of `run`, as the owner.
    ///
    /// `recheck` runs under the run lock, after the state is loaded and before
    /// anything changes. It must refuse when the confirmed snapshot no longer
    /// holds. `request` is the log entry for this action.
    pub(crate) fn remote_answer(
        &self,
        repo: &Repo,
        run: &str,
        question: &str,
        text: &str,
        recheck: &mut dyn FnMut(&RunState) -> Result<(), Refusal>,
        request: &Value,
    ) -> Result<Value, Refusal> {
        self.remote_answer_inner(repo, run, question, text, recheck, request, false, None)
    }

    /// [`Self::remote_answer`], recorded as the leader's when `leader` is set (contract §12,
    /// "Leader answers"). `recheck` then checks the leader's authorization again.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn remote_answer_by(
        &self,
        repo: &Repo,
        run: &str,
        question: &str,
        text: &str,
        recheck: &mut dyn FnMut(&RunState) -> Result<(), Refusal>,
        request: &Value,
        leader: Option<&crate::leader_answer::LeaderMark>,
    ) -> Result<Value, Refusal> {
        self.remote_answer_inner(repo, run, question, text, recheck, request, false, leader)
    }

    /// Records text from the authenticated agent-question page without interpreting it as a
    /// numbered relay. The caller validates the exact selection under the run lock.
    pub(crate) fn agent_page_answer(
        &self,
        repo: &Repo,
        run: &str,
        question: &str,
        text: &str,
        recheck: &mut dyn FnMut(&RunState) -> Result<(), Refusal>,
        request: &Value,
    ) -> Result<Value, Refusal> {
        self.remote_answer_inner(repo, run, question, text, recheck, request, true, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_answer_inner(
        &self,
        repo: &Repo,
        run: &str,
        question: &str,
        text: &str,
        recheck: &mut dyn FnMut(&RunState) -> Result<(), Refusal>,
        request: &Value,
        exact_page: bool,
        leader: Option<&crate::leader_answer::LeaderMark>,
    ) -> Result<Value, Refusal> {
        let dir = state::run_dir(&repo.common_dir, run);
        let _lock = state::lock(&dir)?;
        let mut st = state::load(&repo.common_dir, run)?;
        if self.eval.is_some() || st.eval {
            return Err(crate::approve::eval_refusal());
        }
        // Refusals from here until the save still reach the log, without saving state.
        let logged = |refusal: Refusal| log_refused_before_save(&dir, request, refusal);
        recheck(&st).map_err(logged)?;
        // The lock is lent, so a newer step table can take the run back to a changed step.
        state::with_borrowed_run_lock(state::borrow_run_lock(&dir, &_lock), || {
            self.table.check_binding(&dir)
        })
        .map_err(logged)?;
        crate::signals::ids(&dir, &self.table).map_err(logged)?;
        crate::signals::check_retroactive(&repo.top, &dir, &st).map_err(logged)?;
        crate::retroactive::local::check_moved(repo, &st).map_err(logged)?;
        let settings = Self::open_personal_settings(&st);
        let notify = settings
            .as_ref()
            .is_some_and(|value| value.as_ref().is_ok_and(|settings| settings.notify_waiting));
        let notifications = notifier::Transition::before(&dir, &st, notify);
        let original = st.clone();
        let was_open = original.status == state::RunStatus::Open;
        let answers_before: Vec<_> = original
            .answers
            .iter()
            .filter(|answer| answer.question == question)
            .cloned()
            .collect();
        let mut obj = Map::new();
        obj.insert("question".into(), json!(question));
        obj.insert("text".into(), json!(text));
        if !exact_page
            && request["source"] == "remote-page"
            && request["kind"] == crate::remote_run::KIND
            && let Some(reply) = request.get("reply")
        {
            obj.insert("reply".into(), reply.clone());
        }
        let result = if exact_page {
            let index = st
                .questions
                .iter()
                .position(|q| q.id == question && crate::agent_question::marked(&st, q));
            match index {
                Some(index) if !text.trim().is_empty() => {
                    let before = st.clone();
                    let result = self.record_answer(
                        &mut st,
                        repo,
                        index,
                        text,
                        None,
                        state::AnswerBy::Owner,
                    );
                    if result.is_err() {
                        Self::restore_after_failed_answer(&mut st, repo, before);
                    }
                    result
                }
                _ => Err(Refusal::new(
                    "confirmation-stale",
                    "The marked question is no longer open.",
                    "Call next and request a new confirmation page.",
                )),
            }
        } else {
            self.answer_as(&mut st, repo, &obj, leader)
        };
        let policy_settled = result.is_ok() && self.settle_policy(repo, &mut st, None)?;
        if st.open != original.open {
            st.counted_refusal = None;
        }
        let result = match result {
            Err(refusal)
                if matches!(refusal.code, "config" | "judge-timeout" | "judge-dispatch")
                    && !policy_settled =>
            {
                // As for the `answer` op: keep the state as it was, but log the refusal.
                let saved = state::load(&repo.common_dir, run)?;
                let counted = std::mem::replace(&mut st, original);
                let step = self.open_step(&st, repo).map(|step| step.id);
                Self::keep_counted_tries(&mut st, counted, step);
                st.signals_sha256 = saved.signals_sha256;
                st.previous_signals_sha256 = saved.previous_signals_sha256;
                st.retroactive = saved.retroactive;
                Err(refusal)
            }
            result => result,
        };
        // The packet belongs to the holder. The clicking chat gets a summary only,
        // so it has nothing to follow that would move the run to it.
        let mut reply = match &result {
            Ok(_) => json!({"ok":true}),
            Err(refusal) => refusal.to_json(),
        };
        let by = if leader.is_some() {
            state::AnswerBy::Leader
        } else {
            state::AnswerBy::Owner
        };
        let saved_answer = |st: &RunState| {
            let current: Vec<_> = st
                .answers
                .iter()
                .filter(|answer| answer.question == question)
                .cloned()
                .collect();
            current != answers_before && current.iter().any(|answer| answer.by == by)
        };
        let recorded = result.is_ok() && saved_answer(&st);
        if let Err(error) = notifications.persist(repo, &dir, &mut st, request, &mut reply, None) {
            // Say what happened: the state may be saved although its log entry is not.
            if recorded
                && state::load(&repo.common_dir, run).is_ok_and(|saved| saved_answer(&saved))
            {
                return Err(Refusal::new(
                    "confirmation-log",
                    "The answer is recorded, but its log entry could not be saved reliably.",
                    "Inspect the run state and log before taking further action.",
                ));
            }
            let saved = state::load(&repo.common_dir, run).is_ok_and(|saved| saved_answer(&saved));
            return Err(Refusal::new(
                error.code,
                format!(
                    "{} The answer is {}.",
                    error.message,
                    if saved { "recorded" } else { "not recorded" }
                ),
                error.next,
            ));
        }
        result?;
        // A stop leaves the same run record as a local answer's stop.
        if was_open && st.status == state::RunStatus::Stopped {
            crate::run_record::after_stop(repo, &mut st);
        }
        let holder = st.session.clone();
        Ok(json!({
            "ok": true,
            "run": run,
            "question": question,
            "answer": text,
            "status": st.status,
            "waitingFor": st.waiting_for,
            "openQuestions": st.questions.iter().map(|q| q.id.clone()).collect::<Vec<_>>(),
            "holder": {"session": holder, "scheduledWake": st.turn_wakes.contains_key(&holder)},
        }))
    }
}
