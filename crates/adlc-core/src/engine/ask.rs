//! Answers from a harness's native question prompt (contract §8, "Native owner
//! questions"). Claude Code's `AskUserQuestion` is one implementation.
//!
//! Only a harness hook calls [`Engine::native_answers`]. No op of
//! `handle` reaches it, so neither `serve` nor the MCP tool can submit through it.
//! Each answer goes through the `answer` op's checks and its record path, by the
//! owner, with `source: prompt` in the log.
use super::{Engine, append_request_log};
use crate::native_question as ask;
use crate::refusal::Refusal;
use crate::state::{self, RunState};
use serde_json::{Value, json};

/// What the agent reads after a prompt that recorded nothing.
const ASK_AGAIN: &str = "The run keeps waiting. Call next, then ask again with the packet's nativeQuestion.args exactly.";

impl Engine {
    /// Records the prompt that the guard let through, when it is the current approval
    /// prompt. Only the `PreToolUse` hook calls this, after the guard allowed the call.
    /// Returns the core's plan text for the harness to show the person, when it recorded
    /// the prompt.
    pub fn native_prompt_allowed(
        &self,
        session: &str,
        call: &str,
        questions: &Value,
    ) -> Option<String> {
        if self.eval.is_some() {
            return None;
        }
        let repo = crate::git::discover(self.cwd()).ok()?;
        if crate::prompt_refreeze::is_refreeze_prompt(questions) {
            return crate::prompt_refreeze::record_allowed(&repo, session, call, questions);
        }
        if crate::prompt_stop::is_stop_prompt(questions) {
            return crate::prompt_stop::record_allowed(&repo, session, call, questions);
        }
        crate::prompt_approval::record_allowed(&repo, session, call, questions)
    }

    /// Records the person's answers from one completed native question prompt of
    /// `session`. `completed` holds the harness-neutral fields: `tool`, `questions` as
    /// the agent asked them, `shown` as the tool returned them, and `answers` keyed by
    /// question text. Returns the text for the agent, or `None` when no open run with
    /// the capability belongs to the session.
    pub fn native_answers(&self, session: &str, completed: &Value) -> Option<ask::HookText> {
        let repo = crate::git::discover(self.cwd()).ok()?;
        if let Some(fields) = completed.as_object() {
            ask::note_attended(&repo.common_dir, session, fields);
        }
        let st = state::find_open_run_of(&repo.common_dir, session)?;
        if self.eval.is_some() || !ask::reported(&st) {
            return None;
        }
        // An approval prompt signs or refuses on its own path. It also tells the person
        // when their answer acted on nothing.
        if crate::prompt_approval::is_approval_prompt(&completed["questions"]) {
            return Some(crate::prompt_approval::complete(
                &repo, &st, session, completed,
            ));
        }
        // So does a re-freeze prompt.
        if crate::prompt_refreeze::is_refreeze_prompt(&completed["questions"]) {
            return Some(ask::HookText::agent(crate::prompt_refreeze::complete(
                &repo, &st, session, completed,
            )));
        }
        // So does a stop prompt.
        if crate::prompt_stop::is_stop_prompt(&completed["questions"]) {
            return Some(crate::prompt_stop::complete(&repo, &st, session, completed));
        }
        self.question_answers(&repo, &st, session, completed)
            .map(ask::HookText::agent)
    }

    /// Binds the answers of a prompt of open owner questions, as [`Self::native_answers`].
    fn question_answers(
        &self,
        repo: &crate::git::Repo,
        st: &RunState,
        session: &str,
        completed: &Value,
    ) -> Option<String> {
        let (repo, st) = (repo.clone(), st.clone());
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let step = state::step_id(&dir, st.open).unwrap_or_default();
        let waiting: Vec<String> = ask::plan(&st, &step, &ask::away_off)
            .0
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let request = json!({"op": "answer", "source": "prompt", "session": session, "tool": completed["tool"], "mode": completed["mode"]});
        // `unattended`: no person may have answered, so the agent asks in chat instead.
        let refuse_as = |reason: String, unattended: bool| -> Option<String> {
            let (code, next) = if unattended {
                ("prompt-unattended", ask::ASK_IN_CHAT)
            } else {
                ("prompt-mismatch", ASK_AGAIN)
            };
            // Only a run that waits on a prompt question keeps the reason for its packet.
            if !waiting.is_empty()
                && let Ok(_lock) = state::lock(&dir)
            {
                let refused = ask::Refused {
                    reason: reason.clone(),
                    questions: waiting.clone(),
                    unattended,
                };
                let _ = ask::write_refusal(&dir, &refused);
                let refusal = Refusal::new(code, reason.clone(), next);
                let _ = append_request_log(&dir, &request, &refusal.to_json());
            }
            Some(format!(
                "adlc-next recorded nothing from this prompt: {reason} {next}"
            ))
        };
        let refuse = |reason: String| refuse_as(reason, false);
        if !state::is_self_or_ancestor(&repo.common_dir, &st.session, session) {
            return refuse("This session does not hold the run.".into());
        }
        let asked = &completed["questions"];
        let answers = &completed["answers"];
        // The tool returns the questions that it showed. Anything else is not the shown prompt.
        if completed["shown"] != *asked {
            return refuse("The tool response does not hold the prompt that was asked.".into());
        }
        if !answers.is_object() {
            return refuse("The tool response has no answers.".into());
        }
        let bound = match ask::bind(&st, &step, asked, &ask::away_off) {
            Ok(bound) => bound,
            Err(reason) => return refuse(reason),
        };
        // Fail closed: only a prompt that a person could answer records an owner answer.
        // A forged prompt keeps its own reason above.
        if let Some(reason) = ask::unattended_reason(completed) {
            return refuse_as(reason, true);
        }
        let mut recorded = Vec::new();
        let mut failed: Vec<(String, String)> = Vec::new();
        let mut empty = Vec::new();
        for item in &bound {
            let Some(answer) = ask::answer_for(item, answers) else {
                empty.push(item.id.clone());
                continue;
            };
            let Some(shown) = asked
                .as_array()
                .into_iter()
                .flatten()
                .find(|entry| entry["question"].as_str() == Some(item.text.as_str()))
                .cloned()
            else {
                continue;
            };
            let mut logged = request.clone();
            logged["question"] = json!(item.id);
            logged["text"] = json!(answer);
            let common = repo.common_dir.clone();
            // Under the run lock: the same session holds the run, and the question is
            // still open and still rendered as the prompt showed it.
            let mut recheck = |st: &RunState| -> Result<(), Refusal> {
                if !state::is_self_or_ancestor(&common, &st.session, session) {
                    return Err(Refusal::new(
                        "prompt-mismatch",
                        "This session no longer holds the run.",
                        ASK_AGAIN,
                    ));
                }
                let step =
                    state::step_id(&state::run_dir(&common, &st.run), st.open).unwrap_or_default();
                ask::bind(st, &step, &json!([shown]), &ask::away_off)
                    .map(|_| ())
                    .map_err(|reason| Refusal::new("prompt-mismatch", reason, ASK_AGAIN))
            };
            match self.remote_answer(&repo, &st.run, &item.id, answer, &mut recheck, &logged) {
                Ok(_) => recorded.push(format!("{}: {answer}", item.id)),
                Err(refusal) => failed.push((item.id.clone(), refusal.message)),
            }
        }
        if failed.is_empty() && !recorded.is_empty() {
            ask::clear_refusal(&dir);
        }
        // The agent gets no packet from the prompt. When the answers let the run go on,
        // record the step's planner offer, as the packet of `next` would.
        if !recorded.is_empty()
            && let Ok(now) = state::load(&repo.common_dir, &st.run)
        {
            self.reoffer_open_dispatch(&dir, &now, &repo);
        }
        if !failed.is_empty()
            && let Ok(_lock) = state::lock(&dir)
        {
            let refused = ask::Refused {
                reason: failed
                    .iter()
                    .map(|(id, message)| format!("{id}: {message}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                questions: failed.iter().map(|(id, _)| id.clone()).collect(),
                unattended: false,
            };
            let _ = ask::write_refusal(&dir, &refused);
        }
        let mut text = Vec::new();
        if !recorded.is_empty() {
            text.push(format!(
                "adlc-next recorded the owner's answers from this prompt: {}. Do not call answer for them.",
                recorded.join("; ")
            ));
        }
        for (id, message) in &failed {
            text.push(format!("adlc-next recorded nothing for {id}: {message}"));
        }
        if !empty.is_empty() {
            text.push(format!(
                "The prompt holds no answer for {}.",
                empty.join(", ")
            ));
        }
        text.push(if failed.is_empty() && empty.is_empty() {
            "Call next.".into()
        } else {
            ASK_AGAIN.into()
        });
        Some(text.join(" "))
    }
}
