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
            "The ticket is locked.",
            "Start a new run to change this decision.",
        ));
    }
    adlc_packs::test_record::verify_ticket(&repo.top, st.folder(), &dir)
        .map_err(|e| Refusal::new("not-ready", e.message, e.next))?;
    let expected = adlc_packs::test_record::sealed_ticket_digest(&dir).map_err(io)?;
    adlc_ticket::plan::reset_answer_baseline(&repo.top, &st.run, st.folder(), &dir, &question.id)
        .map_err(crate::planning::problems)?;
    let path = repo
        .top
        .join(format!(".adlc/changes/{}/ticket.json", st.folder()));
    let written = adlc_ticket::ticket::record_answer_from(
        &path,
        &question.id,
        &question.text,
        text,
        by.as_str(),
        replace,
        expected.as_deref(),
    )
    .map_err(|e| crate::planning::ticket_write_error(&repo.top, st.folder(), &dir, &e))?;
    if let Some(written) = written {
        adlc_packs::test_record::seal_ticket(&repo.top, st.folder(), &dir, &written)
            .map_err(|e| Refusal::new("not-ready", e.message, e.next))?;
    }
    Ok(())
}

pub(crate) struct AwayTakeError {
    pub taken: Vec<Answer>,
    pub refusal: Refusal,
}

impl Engine {
    pub(crate) fn eligible_away_questions(
        &self,
        st: &RunState,
        repo: &Repo,
        except: &[&str],
    ) -> Vec<Question> {
        self.eligible_planner_questions(st, repo, except, &["questions"])
    }

    /// [`Self::eligible_away_questions`] at any open step of `steps`.
    pub(crate) fn eligible_planner_questions(
        &self,
        st: &RunState,
        repo: &Repo,
        except: &[&str],
        steps: &[&str],
    ) -> Vec<Question> {
        if st.eval
            || st.status != RunStatus::Open
            || self
                .open_step(st, repo)
                .is_none_or(|s| !steps.contains(&s.id))
            || !st
                .questions
                .iter()
                .any(|q| !except.contains(&q.id.as_str()) && q.recommended.is_some())
        {
            return vec![];
        }
        // Only validated planner ids from questions.json qualify, never a core-owned question.
        let Ok(plan) = adlc_ticket::plan::check_plan(
            &repo.top,
            &st.run,
            st.folder(),
            &adlc_ticket::program::Lookup::from_env(&repo.top),
        ) else {
            return vec![];
        };
        let Ok(planned) = adlc_ticket::plan::questions(&plan) else {
            return vec![];
        };
        st.questions
            .iter()
            .filter(|q| {
                !except.contains(&q.id.as_str())
                    && !crate::agent_question::marked(st, q)
                    && planned.iter().any(|p| {
                        p.id == q.id
                            && p.text == q.text
                            && p.options == q.options
                            && p.recommended == q.recommended
                            && p.reason == q.reason
                    })
            })
            .cloned()
            .collect()
    }

    pub(crate) fn away_wake(&self, st: &RunState, repo: &Repo) -> Result<Option<u64>, Refusal> {
        let questions = self.eligible_away_questions(st, repo, &[]);
        if questions.is_empty() {
            return Ok(None);
        }
        let Some(delay) = delay(&Settings::load()?.owner_away) else {
            return Ok(None);
        };
        let now = now_millis();
        Ok(questions
            .iter()
            .filter_map(|q| st.asked.get(&q.id))
            .map(|asked| asked.saturating_add(delay).saturating_sub(now))
            .min())
    }

    pub(crate) fn take_away_answers(
        &self,
        st: &mut RunState,
        repo: &Repo,
        except: &[&str],
    ) -> Result<Vec<Answer>, AwayTakeError> {
        let questions = self.eligible_away_questions(st, repo, except);
        if questions.is_empty() {
            return Ok(vec![]);
        }
        let setting = Settings::load()
            .map_err(|refusal| AwayTakeError {
                taken: vec![],
                refusal,
            })?
            .owner_away;
        let Some(delay) = delay(&setting) else {
            return Ok(vec![]);
        };
        let now = now_millis();
        let due: Vec<_> = questions
            .iter()
            .filter(|q| {
                !except.contains(&q.id.as_str())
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
                return Err(AwayTakeError {
                    taken,
                    refusal: error,
                });
            }
            let answer = st
                .answers
                .iter()
                .find(|a| a.question == question.id)
                .unwrap()
                .clone();
            if let Err(error) = state::save_atomic(&dir, st) {
                *st = before;
                return Err(AwayTakeError {
                    taken,
                    refusal: io(error),
                });
            }
            taken.push(answer.clone());
            if let Err(error) = state::append_log(
                &dir,
                &json!({"ts":answer.at,"event":"away-answer","question":answer.question,"answer":answer.text,"setting":setting}),
            ) {
                return Err(AwayTakeError {
                    taken,
                    refusal: io(error),
                });
            }
        }
        Ok(taken)
    }

    pub(crate) fn replace_away_answer(
        &self,
        st: &mut RunState,
        repo: &Repo,
        id: &str,
        text: &str,
        owner_words: Option<&str>,
    ) -> Result<Value, Refusal> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let covered = crate::planning::covered_plan(&repo.top, &st.run)?;
        let mut paths = vec![
            repo.top
                .join(format!(".adlc/changes/{}/ticket.json", st.folder())),
            dir.join("ticket-seal.json"),
            dir.join("ticket-sealed.json"),
            dir.join("decisions.json"),
            dir.join("current-approval.json"),
            dir.join(format!(
                "{}.txt",
                adlc_ticket::approval::change_id(&covered)
            )),
            dir.join("log.jsonl"),
        ];
        // A later other option of the same change round rewrites that round's request.
        if let Some(change) = open_change_round(st) {
            paths.push(dir.join(format!("{change}.txt")));
        }
        let saved = paths
            .iter()
            .map(|path| match std::fs::read(path) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(io(error)),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut pending = st.clone();
        let packet = match self.replace_away_answer_pending(
            &mut pending,
            repo,
            id,
            text,
            owner_words,
        ) {
            Ok(packet) => packet,
            Err(error) => {
                // Restore only files this request changed, under the run lock.
                for (path, before) in paths.iter().zip(saved) {
                    if std::fs::read(path).ok() == before {
                        continue;
                    }
                    let restored = match before {
                        Some(bytes) => std::fs::write(path, bytes),
                        None => std::fs::remove_file(path),
                    };
                    restored.map_err(|restore| Refusal::new("state-io",
                        format!("Replacement failed: {} Recovery failed at {}: {restore}.", error.message, path.display()),
                        "Restore the run's ticket and state files from backup before retrying the answer."))?;
                }
                return Err(error);
            }
        };
        *st = pending;
        Ok(packet)
    }

    fn replace_away_answer_pending(
        &self,
        st: &mut RunState,
        repo: &Repo,
        id: &str,
        text: &str,
        owner_words: Option<&str>,
    ) -> Result<Value, Refusal> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let step = self.open_step(st, repo).map(|s| s.id);
        if !matches!(step, Some("questions" | "plan-approval"))
            || crate::planning::has_approval(&repo.top, &st.run)?
        {
            return Err(Refusal::new(
                "answer-after-approval",
                "The plan is approved, so this answer can no longer change.",
                "Start a new run for the changed requirement.",
            ));
        }
        let question = st.planning_questions.get(id).cloned().ok_or_else(|| {
            Refusal::new(
                "away-question-missing",
                "This run started before away answers kept their questions, so this away answer cannot be replaced.",
                "Start a new run for the changed requirement.",
            )
        })?;
        let chosen = Self::check_answer_options(&question, text)?;
        crate::answer_choice::check_reply(&question, text, owner_words)?;
        let text = chosen.text.as_str();
        adlc_packs::test_record::verify_ticket(&repo.top, st.folder(), &dir)
            .map_err(|e| Refusal::new("not-ready", e.message, e.next))?;
        self.packet(st, repo)?;
        if st.capabilities.get("modelPerDispatch") == Some(&true) {
            crate::models::load(&repo.top)?;
        }
        crate::engine::adapter::parse_harness(st.harness.as_ref())?;
        if step == Some("plan-approval") {
            let covered = crate::planning::covered_plan(&repo.top, &st.run)?;
            let mut request = format!("The owner answered `{id}`: `{text}`");
            let recommended = st
                .answers
                .iter()
                .any(|a| a.question == id && a.by == AnswerBy::Recommended);
            let round = recommended.then(|| open_change_round(st)).flatten();
            // The planner gets each other option of this change round, not only the last one.
            if recommended {
                st.recommended_changes.push(request);
                request = st.recommended_changes.join("\n");
            }
            if let Some(round) = round {
                // The change round is open already: its request gets the new line, and the
                // planner that the first answer dispatched reads all of them.
                std::fs::write(dir.join(format!("{round}.txt")), &request).map_err(io)?;
                if let Some(answer) = st.answers.iter_mut().rev().find(|a| a.question == round) {
                    answer.text = request;
                }
            } else {
                record_plan_change(&dir, &covered, st, request).map_err(io)?;
            }
        }
        let answer = st
            .answers
            .iter_mut()
            .find(|a| a.question == id && a.by.replaceable(st.recommended_frozen))
            .unwrap();
        let event = if answer.by == AnswerBy::Recommended {
            "recommended-answer-replaced"
        } else {
            "away-answer-replaced"
        };
        answer.text = text.into();
        answer.reply = crate::answer_choice::owner_reply(&chosen, owner_words);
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
            &json!({"ts":now_millis(),"event":event,"question":id,"answer":text}),
        )
        .map_err(io)?;
        Ok(packet)
    }
}

/// Record the owner's `change` of the covered plan, with the change request that the planner
/// reads: the decision on the approval and the two answers. The open questions go.
pub(crate) fn record_plan_change(
    dir: &std::path::Path,
    covered: &adlc_ticket::approval::Covered,
    st: &mut RunState,
    request: String,
) -> std::io::Result<()> {
    let approval = format!("approval-{}", &covered.hash()[7..19]);
    let change = adlc_ticket::approval::change_id(covered);
    adlc_ticket::approval::decide(dir, covered, &[(&approval, "change")])?;
    adlc_ticket::approval::record_change(dir, covered, &request)?;
    for (question, text) in [(approval, "change".to_owned()), (change, request)] {
        st.answers.push(Answer {
            reply: None,
            question,
            text,
            by: AnswerBy::Owner,
            at: now_millis(),
        });
    }
    st.questions.clear();
    Ok(())
}

/// The change request of the open change round for recommended answers: the last `change-`
/// answer, while no approval question is open after the owner's first other option.
fn open_change_round(st: &RunState) -> Option<String> {
    if st.recommended_changes.is_empty()
        || st.recommended_frozen
        || st.questions.iter().any(|q| q.id.starts_with("approval-"))
    {
        return None;
    }
    st.answers
        .iter()
        .rev()
        .find(|a| a.question.starts_with("change-"))
        .map(|a| a.question.clone())
}
