//! The personal away policy. Only planner questions can be answered.
use crate::{
    engine::{Engine, now_millis},
    git::Repo,
    refusal::Refusal,
    settings::Settings,
    state::{self, Answer, AnswerBy, Question, RunState, RunStatus, WaitingFor},
};
use serde_json::{Value, json};

fn io(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "state-io",
        format!("Cannot record the answer: {error}."),
        "Make the run folder writable, then repeat the request.",
    )
}

fn delay(setting: &str) -> Option<u64> {
    match setting {
        "5m" => Some(300_000),
        "10m" => Some(600_000),
        "30m" => Some(1_800_000),
        "1h" => Some(3_600_000),
        _ => None,
    }
}

pub fn answers(st: &RunState) -> Vec<Answer> {
    st.answers
        .iter()
        .filter(|a| a.by == AnswerBy::Away)
        .cloned()
        .collect()
}

pub fn notice(st: &RunState) -> String {
    let answers = answers(st);
    if answers.is_empty() {
        return String::new();
    }
    format!(
        "\n\n#### Answered while you were away\n{}",
        answers
            .iter()
            .map(|a| { format!("- {}: {} (at {} Unix ms)", a.question, a.text, a.at) })
            .collect::<Vec<_>>()
            .join("\n")
    )
}

/// Writes through the ticket seal. A replacement clears the previous spec link.
pub(crate) fn write_answer(
    repo: &Repo,
    st: &RunState,
    question: &Question,
    text: &str,
    by: AnswerBy,
    replace: bool,
) -> Result<(), Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if dir.join("ticket-lock.json").exists() {
        return Err(Refusal::new(
            "not-ready",
            "The ticket is frozen.",
            "Start a new run to change this decision.",
        ));
    }
    adlc_packs::freeze::verify_ticket(&repo.top, &st.run, &dir)
        .map_err(|e| Refusal::new("not-ready", e.message, e.next))?;
    let expected = adlc_packs::freeze::sealed_ticket_digest(&dir).map_err(io)?;
    adlc_ticket::plan::reset_answer_baseline(&repo.top, &st.run, &dir, &question.id)
        .map_err(crate::planning::problems)?;
    let path = repo
        .top
        .join(format!(".adlc/changes/{}/ticket.json", st.run));
    let written = adlc_ticket::ticket::record_answer_from(
        &path,
        &question.id,
        &question.text,
        text,
        match by {
            AnswerBy::Owner => "owner",
            AnswerBy::Away => "away",
        },
        replace,
        expected.as_deref(),
    )
    .map_err(|e| crate::planning::ticket_write_error(&repo.top, &st.run, &dir, &e))?;
    if let Some(written) = written {
        adlc_packs::freeze::seal_ticket(&repo.top, &st.run, &dir, &written)
            .map_err(|e| Refusal::new("not-ready", e.message, e.next))?;
    }
    Ok(())
}

impl Engine {
    pub(crate) fn away_wake(&self, st: &RunState, repo: &Repo) -> Result<Option<u64>, Refusal> {
        if st.status != RunStatus::Open
            || self.open_step(st, repo).is_none_or(|s| s.id != "questions")
        {
            return Ok(None);
        }
        let Some(delay) = delay(&Settings::load()?.owner_away) else {
            return Ok(None);
        };
        let now = now_millis();
        Ok(st
            .questions
            .iter()
            .filter(|q| q.recommended.is_some())
            .filter_map(|q| st.asked.get(&q.id))
            .map(|asked| asked.saturating_add(delay).saturating_sub(now))
            .min())
    }

    pub(crate) fn take_away_answers(
        &self,
        st: &mut RunState,
        repo: &Repo,
        except: Option<&str>,
    ) -> Result<Vec<Answer>, Refusal> {
        if st.status != RunStatus::Open
            || self.open_step(st, repo).is_none_or(|s| s.id != "questions")
        {
            return Ok(vec![]);
        }
        let setting = Settings::load()?.owner_away;
        let Some(delay) = delay(&setting) else {
            return Ok(vec![]);
        };
        let now = now_millis();
        let due: Vec<_> = st
            .questions
            .iter()
            .filter(|q| {
                Some(q.id.as_str()) != except
                    && q.recommended.is_some()
                    && st
                        .asked
                        .get(&q.id)
                        .is_some_and(|asked| now >= asked.saturating_add(delay))
            })
            .cloned()
            .collect();
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let mut taken = Vec::new();
        for question in due {
            let Some(index) = st.questions.iter().position(|q| q.id == question.id) else {
                continue;
            };
            let text = question
                .recommended
                .as_deref()
                .expect("filtered recommendation");
            // The normal answer path checks dispatch before writing the ticket.
            let before = st.clone();
            if let Err(error) = self.record_owner_answer(st, repo, index, text, AnswerBy::Away) {
                *st = before;
                return Err(error);
            }
            let answer = st
                .answers
                .iter()
                .find(|a| a.question == question.id)
                .unwrap()
                .clone();
            state::save_atomic(&dir, st).map_err(io)?;
            state::append_log(&dir, &json!({"ts":answer.at,"event":"away-answer","question":answer.question,"answer":answer.text,"setting":setting})).map_err(io)?;
            taken.push(answer);
        }
        Ok(taken)
    }

    pub(crate) fn replace_away_answer(
        &self,
        st: &mut RunState,
        repo: &Repo,
        id: &str,
        text: &str,
    ) -> Result<Value, Refusal> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let step = self.open_step(st, repo).map(|s| s.id);
        if !matches!(step, Some("questions" | "plan-approval"))
            || crate::planning::has_approval(&repo.top, &st.run)?
        {
            return Err(Refusal::new(
                "answer-after-approval",
                "This away answer can no longer be changed.",
                "Start a new run for the changed requirement.",
            ));
        }
        let ticket = adlc_ticket::ticket::load(
            &repo
                .top
                .join(format!(".adlc/changes/{}/ticket.json", st.run)),
            &st.run,
        )
        .map_err(crate::planning::problems)?;
        let decision = adlc_ticket::ticket::decisions(&ticket)
            .into_iter()
            .find(|d| d.id == id)
            .ok_or_else(|| io("the away decision is missing from ticket.json"))?;
        adlc_packs::freeze::verify_ticket(&repo.top, &st.run, &dir)
            .map_err(|e| Refusal::new("not-ready", e.message, e.next))?;
        if step == Some("plan-approval") {
            let covered = crate::planning::covered_plan(&repo.top, &st.run)?;
            let approval = format!("approval-{}", &covered.hash()[7..19]);
            let change = adlc_ticket::approval::change_id(&covered);
            let request = format!("The owner answered `{id}`: `{text}`");
            adlc_ticket::approval::decide(&dir, &covered, &[(&approval, "change")]).map_err(io)?;
            adlc_ticket::approval::record_change(&dir, &covered, &request).map_err(io)?;
            for (question, text) in [(approval, "change".into()), (change, request)] {
                st.answers.push(Answer {
                    question,
                    text,
                    by: AnswerBy::Owner,
                    at: now_millis(),
                });
            }
            st.questions.clear();
        }
        let question = Question {
            id: id.into(),
            text: decision.question,
            options: vec![],
            recommended: None,
            reason: None,
        };
        let answer = st
            .answers
            .iter_mut()
            .find(|a| a.question == id && a.by == AnswerBy::Away)
            .unwrap();
        answer.text = text.into();
        answer.by = AnswerBy::Owner;
        answer.at = now_millis();
        if st.questions.is_empty() {
            st.waiting_for = WaitingFor::Agent;
        }
        // A dispatch refusal must not leave a rewritten ticket behind a rolled-back answer.
        let packet = self.packet(st, repo)?;
        write_answer(repo, st, &question, text, AnswerBy::Owner, true)?;
        state::append_log(
            &dir,
            &json!({"ts":now_millis(),"event":"away-answer-replaced","question":id,"answer":text}),
        )
        .map_err(io)?;
        Ok(packet)
    }
}
