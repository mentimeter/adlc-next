//! The core-owned record of a run's decisions (contract 7.2, "The decision record").
//!
//! The record is derived from the answers in run state. Agents never write it.
use crate::git::git;
use crate::refusal::Refusal;
use crate::state::{AnswerBy, RunState};
use adlc_evidence::run_data::DECISION_RECORD;
use serde_json::{Map, Value, json};
use std::path::Path;

/// The record's path, relative to the repository root.
pub fn path(run: &str) -> String {
    format!(".adlc/changes/{run}/{DECISION_RECORD}")
}

/// The kind of decision that an answer settles.
fn kind(st: &RunState, id: &str) -> &'static str {
    if id.starts_with("approval-") {
        "approval"
    } else if id.starts_with("handover-") {
        "handover"
    } else if st.planning_questions.contains_key(id) {
        "planning"
    } else {
        "core"
    }
}

/// The record for a run: one entry for each recorded answer, in order. Eval answers stay out.
pub fn build(st: &RunState) -> Value {
    let decisions: Vec<Value> = st
        .answers
        .iter()
        .filter(|answer| answer.by != AnswerBy::Eval)
        .map(|answer| {
            let id = answer.question.as_str();
            let mut entry = Map::new();
            entry.insert("id".into(), json!(id));
            entry.insert("kind".into(), json!(kind(st, id)));
            entry.insert("source".into(), json!(answer.by.as_str()));
            if let Some(question) = st.planning_questions.get(id) {
                entry.insert("question".into(), json!(question.text));
                if !question.options.is_empty() {
                    entry.insert("options".into(), json!(question.options));
                }
            }
            entry.insert("answer".into(), json!(answer.text));
            if let Some(reply) = &answer.reply {
                entry.insert("reply".into(), json!(reply));
            }
            if let Some(asked) = st.asked.get(id) {
                entry.insert("askedAt".into(), json!(asked));
            }
            entry.insert("answeredAt".into(), json!(answer.at));
            Value::Object(entry)
        })
        .collect();
    json!({"run": st.run, "decisions": decisions})
}

/// The exact bytes the core writes for a run's record.
pub fn bytes(st: &RunState) -> Vec<u8> {
    let mut text = serde_json::to_vec_pretty(&build(st)).expect("a JSON value serializes");
    text.push(b'\n');
    text
}

fn forged(run: &str) -> Refusal {
    let path = path(run);
    Refusal::new(
        "decision-record-forged",
        format!("{path} exists, but the core has not written the decision record."),
        format!(
            "Remove {path} and commit the removal, then call done. Only the core writes the decision record."
        ),
    )
}

/// Refuses a record in the working tree or at HEAD before the core writes one.
pub(crate) fn check_unwritten(top: &Path, run: &str) -> Result<(), Refusal> {
    let path = path(run);
    match std::fs::symlink_metadata(top.join(&path)) {
        Ok(_) => return Err(forged(run)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Refusal::new(
                "decision-record-unreadable",
                format!("Cannot inspect {path}: {error}."),
                "Make the run folder readable, then call done.",
            ));
        }
    }
    let born = crate::git::git_input(top, &["rev-parse", "--verify", "-q", "HEAD^{tree}"], &[])?;
    if !born.status.success() {
        return Ok(());
    }
    let listed = git(top, &["ls-tree", "-z", "--name-only", "HEAD", "--", &path])?;
    if listed.is_empty() {
        Ok(())
    } else {
        Err(forged(run))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Answer, Question};

    fn state() -> RunState {
        let mut st: RunState = serde_json::from_value(json!({
            "run": "T-1",
            "request": "Synthetic request",
            "session": "s-1",
            "open": 0,
            "status": "open",
            "flail": {},
            "waiting_for": "agent",
            "questions": [],
            "answers": [],
        }))
        .unwrap();
        for (id, options) in [("D1", vec!["Keep", "Drop"]), ("D2", vec![])] {
            st.planning_questions.insert(
                id.into(),
                Question {
                    id: id.into(),
                    text: format!("Question {id}?"),
                    options: options.into_iter().map(String::from).collect(),
                    recommended: None,
                    reason: None,
                },
            );
            st.asked.insert(id.into(), 10);
        }
        st
    }

    fn answer(question: &str, text: &str, reply: Option<&str>, by: AnswerBy, at: u64) -> Answer {
        Answer {
            question: question.into(),
            text: text.into(),
            reply: reply.map(String::from),
            by,
            at,
        }
    }

    #[test]
    fn entries_carry_source_kind_and_timestamps() {
        let mut st = state();
        st.answers = vec![
            answer("D1", "Keep", Some("1"), AnswerBy::Owner, 20),
            answer("D2", "Use the short form", None, AnswerBy::Away, 30),
            answer(
                "approval-0123456789ab",
                "approve",
                None,
                AnswerBy::Express,
                40,
            ),
            answer("handover-build", "retry", None, AnswerBy::Owner, 50),
            answer("test-command", "make test", None, AnswerBy::Owner, 60),
        ];
        assert_eq!(
            build(&st),
            json!({"run": "T-1", "decisions": [
                {"id": "D1", "kind": "planning", "source": "owner", "question": "Question D1?",
                 "options": ["Keep", "Drop"], "answer": "Keep", "reply": "1",
                 "askedAt": 10, "answeredAt": 20},
                {"id": "D2", "kind": "planning", "source": "away", "question": "Question D2?",
                 "answer": "Use the short form", "askedAt": 10, "answeredAt": 30},
                {"id": "approval-0123456789ab", "kind": "approval", "source": "express",
                 "answer": "approve", "answeredAt": 40},
                {"id": "handover-build", "kind": "handover", "source": "owner",
                 "answer": "retry", "answeredAt": 50},
                {"id": "test-command", "kind": "core", "source": "owner",
                 "answer": "make test", "answeredAt": 60},
            ]})
        );
    }

    #[test]
    fn eval_answers_stay_out() {
        let mut st = state();
        st.answers = vec![
            answer("D1", "Drop", None, AnswerBy::Eval, 20),
            answer("approval-0123456789ab", "approve", None, AnswerBy::Eval, 30),
            answer("D2", "Short", None, AnswerBy::Owner, 40),
        ];
        let record = build(&st);
        let ids: Vec<_> = record["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["D2"]);
    }

    #[test]
    fn a_replaced_answer_keeps_both_entries_in_order() {
        let mut st = state();
        st.answers = vec![
            answer("D1", "Keep", None, AnswerBy::Away, 20),
            answer("D1", "Drop", None, AnswerBy::Owner, 30),
        ];
        let record = build(&st);
        assert_eq!(record["decisions"][0]["source"], "away");
        assert_eq!(record["decisions"][1]["source"], "owner");
        assert_eq!(record["decisions"][1]["answer"], "Drop");
    }

    #[test]
    fn bytes_are_stable_pretty_json_with_a_final_newline() {
        let mut st = state();
        st.answers = vec![answer("D1", "Keep", None, AnswerBy::Owner, 20)];
        let text = bytes(&st);
        assert_eq!(text, bytes(&st));
        assert!(text.ends_with(b"}\n"));
        let parsed: Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(parsed, build(&st));
    }

    #[test]
    fn the_record_name_is_listed_run_data() {
        assert!(adlc_evidence::run_data::listed(DECISION_RECORD));
        assert!(adlc_evidence::run_data::exempt(
            "T-1",
            path("T-1").as_bytes(),
            b"000000",
            b"100644",
            &[]
        ));
    }

    fn git_in(dir: &Path, args: &[&str]) {
        git(dir, args).unwrap();
    }

    #[test]
    fn agent_written_records_are_refused_until_the_core_writes_one() {
        let repo = crate::testutil::temp_repo("decision-record-forged");
        let top: &Path = &repo;
        // An unborn HEAD with no record passes.
        check_unwritten(top, "T-1").unwrap();
        git_in(top, &["commit", "-q", "--allow-empty", "-m", "Base"]);
        check_unwritten(top, "T-1").unwrap();

        let file = top.join(path("T-1"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}\n").unwrap();
        let refusal = check_unwritten(top, "T-1").unwrap_err();
        assert_eq!(refusal.code, "decision-record-forged");
        assert!(
            refusal.next.contains("Only the core writes"),
            "{}",
            refusal.next
        );

        // A committed copy is refused even after the working copy is gone.
        git_in(top, &["add", "--", &path("T-1")]);
        git_in(top, &["commit", "-q", "-m", "Forged record"]);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            check_unwritten(top, "T-1").unwrap_err().code,
            "decision-record-forged"
        );

        // Committing the removal clears the refusal. Other runs' records do not count here.
        git_in(top, &["commit", "-q", "-am", "Remove the record"]);
        check_unwritten(top, "T-1").unwrap();
        check_unwritten(top, "T-2").unwrap();
    }
}
