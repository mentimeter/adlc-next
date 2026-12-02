//! The core-owned record of a run's decisions (contract 7.2, "The decision record").
//!
//! The record is derived from the answers in run state. Agents never write it.
use crate::git::git;
use crate::refusal::Refusal;
use crate::state::{Answer, AnswerBy, RunState, RunStatus};
use adlc_evidence::run_data::DECISION_RECORD;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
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

/// The most characters of a refused reply that run state and the record keep, with the marker.
pub const REFUSED_REPLY_CHARS: usize = 2000;

/// A refused reply is untrusted text: redact known values and common secret forms, then cut it
/// to [`REFUSED_REPLY_CHARS`] characters, ending a cut reply with `…`.
pub fn clean_reply(text: &str, known: &[&str]) -> String {
    let scrubbed = adlc_evidence::scrub(text, known);
    let mut chars = scrubbed.chars();
    let mut kept: String = chars.by_ref().take(REFUSED_REPLY_CHARS).collect();
    if chars.next().is_some() {
        kept.pop();
        kept.push('…');
    }
    kept
}

fn is_retry(answer: &Answer) -> bool {
    answer.question.starts_with("handover-") && answer.text.trim().eq_ignore_ascii_case("retry")
}

fn is_stop(answer: &Answer) -> bool {
    answer.text.trim().eq_ignore_ascii_case("stop")
}

/// The refused replies to `id` after `after` and at or before `until`.
fn refused(st: &RunState, id: &str, after: Option<u64>, until: u64) -> Vec<Value> {
    st.refused_replies
        .iter()
        .filter(|refused| {
            refused.question == id
                && after.is_none_or(|after| refused.at > after)
                && refused.at <= until
        })
        .map(|refused| {
            json!({"reply": clean_reply(&refused.reply, &[]), "code": refused.code, "at": refused.at})
        })
        .collect()
}

fn entry(st: &RunState, answer: &Answer, retries: u32, refused: Vec<Value>) -> Value {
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
    if !refused.is_empty() {
        entry.insert("refused".into(), Value::Array(refused));
    }
    if retries > 0 {
        entry.insert("retries".into(), json!(retries));
    }
    if let Some(asked) = st.asked.get(id) {
        entry.insert("askedAt".into(), json!(asked));
    }
    entry.insert("answeredAt".into(), json!(answer.at));
    Value::Object(entry)
}

/// The stop entry, unless the run did not stop, an eval stopped it, or a recorded `stop`
/// answer to the stopping question already holds the stop.
fn stop_entry(st: &RunState, answers: &[&Answer]) -> Option<Value> {
    let stopped = st.stopped.as_ref()?;
    let by = stopped["by"].as_str().unwrap_or("owner");
    if st.status != RunStatus::Stopped || by == "eval" {
        return None;
    }
    if let Some(question) = stopped["question"].as_str()
        && answers
            .iter()
            .rev()
            .find(|answer| answer.question == question)
            .is_some_and(|answer| is_stop(answer))
    {
        return None;
    }
    let mut entry = Map::new();
    entry.insert("id".into(), json!("stop"));
    entry.insert("kind".into(), json!("stop"));
    entry.insert("source".into(), json!(by));
    if let Some(step) = &st.stopped_step {
        entry.insert("step".into(), json!(step));
    }
    let answer = if stopped["policy"] == "undo" {
        "undo"
    } else {
        "stop"
    };
    entry.insert("answer".into(), json!(answer));
    if let Some(reason) = stopped["reason"].as_str() {
        entry.insert("reason".into(), json!(reason));
    }
    if let Some(at) = st.stopped_at {
        entry.insert("answeredAt".into(), json!(at));
    }
    Some(Value::Object(entry))
}

/// The record for a run: one entry for each recorded answer, in order, and the stop last.
/// A handover `retry` with a later answer to the same handover folds into that answer's
/// entry. Eval answers stay out.
pub fn build(st: &RunState) -> Value {
    let answers: Vec<&Answer> = st
        .answers
        .iter()
        .filter(|answer| answer.by != AnswerBy::Eval)
        .collect();
    let mut decisions = Vec::new();
    // Per question id: the previous answer time, and the retries and refused replies folded so far.
    let mut previous: BTreeMap<&str, u64> = BTreeMap::new();
    let mut folded: BTreeMap<&str, (u32, Vec<Value>)> = BTreeMap::new();
    for (index, answer) in answers.iter().enumerate() {
        let id = answer.question.as_str();
        let mut replies = refused(st, id, previous.get(id).copied(), answer.at);
        previous.insert(id, answer.at);
        let later = answers[index + 1..].iter().any(|next| next.question == id);
        let (retries, mut earlier) = folded.remove(id).unwrap_or_default();
        earlier.append(&mut replies);
        if is_retry(answer) && later {
            folded.insert(id, (retries + 1, earlier));
            continue;
        }
        decisions.push(entry(st, answer, retries, earlier));
    }
    decisions.extend(stop_entry(st, &answers));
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
    fn refused_replies_fold_into_the_answer_that_follows() {
        let mut st = state();
        st.refuse_reply("D1", "yes", "unclear-answer", 15);
        st.refuse_reply("D1", "3", "not-an-answer", 18);
        st.refuse_reply("D2", "", "not-an-answer", 19);
        st.answers = vec![
            answer("D1", "Keep", Some("1"), AnswerBy::Owner, 20),
            answer("D2", "Short", None, AnswerBy::Owner, 30),
        ];
        // A reply refused after the last answer to a question stays out.
        st.refuse_reply("D1", "later", "unclear-answer", 40);
        let record = build(&st);
        assert_eq!(
            record["decisions"][0]["refused"],
            json!([
                {"reply": "yes", "code": "unclear-answer", "at": 15},
                {"reply": "3", "code": "not-an-answer", "at": 18},
            ])
        );
        assert_eq!(
            record["decisions"][1]["refused"],
            json!([{"reply": "", "code": "not-an-answer", "at": 19}])
        );
    }

    #[test]
    fn a_replacement_carries_only_the_replies_refused_after_the_first_answer() {
        let mut st = state();
        st.refuse_reply("D1", "maybe", "unclear-answer", 15);
        st.refuse_reply("D1", "9", "not-an-answer", 25);
        st.answers = vec![
            answer("D1", "Keep", None, AnswerBy::Away, 20),
            answer("D1", "Drop", None, AnswerBy::Owner, 30),
        ];
        let record = build(&st);
        assert_eq!(record["decisions"][0]["refused"][0]["reply"], "maybe");
        assert_eq!(record["decisions"][1]["refused"][0]["reply"], "9");
        assert_eq!(
            record["decisions"][1]["refused"].as_array().unwrap().len(),
            1
        );
    }

    #[test]
    fn handover_retries_fold_into_the_final_entry() {
        let mut st = state();
        st.refuse_reply("handover-build", "yes", "unclear-answer", 45);
        st.answers = vec![
            answer("handover-build", "retry", None, AnswerBy::Owner, 50),
            answer("handover-test", "retry", None, AnswerBy::Owner, 55),
            answer("handover-build", "retry", None, AnswerBy::Eval, 58),
            answer("handover-build", "retry", None, AnswerBy::Policy, 60),
            answer("handover-build", "stop", None, AnswerBy::Owner, 70),
        ];
        st.status = RunStatus::Stopped;
        st.stopped = Some(
            json!({"by":"owner","moment":"handover-build","policy":"stop",
            "question":"handover-build","reason":"The owner chose to stop at handover-build."}),
        );
        st.stopped_at = Some(70);
        assert_eq!(
            build(&st)["decisions"],
            json!([
                {"id": "handover-test", "kind": "handover", "source": "owner",
                 "answer": "retry", "answeredAt": 55},
                {"id": "handover-build", "kind": "handover", "source": "owner", "answer": "stop",
                 "refused": [{"reply": "yes", "code": "unclear-answer", "at": 45}],
                 "retries": 2, "answeredAt": 70},
            ])
        );
    }

    #[test]
    fn a_stop_is_recorded_once() {
        let mut st = state();
        st.answers = vec![answer("D1", "Keep", None, AnswerBy::Owner, 20)];
        st.status = RunStatus::Stopped;
        st.stopped = Some(
            json!({"by":"owner","moment":"build","policy":"stop","question":null,
            "reason":"The owner stopped this run."}),
        );
        st.stopped_at = Some(90);
        st.stopped_step = Some("build".into());
        assert_eq!(
            build(&st)["decisions"][1],
            json!({"id": "stop", "kind": "stop", "source": "owner", "step": "build",
                   "answer": "stop", "reason": "The owner stopped this run.", "answeredAt": 90})
        );
        assert_eq!(build(&st)["decisions"].as_array().unwrap().len(), 2);

        // An undo stop records `undo`. An older run has no stop time or step.
        st.stopped = Some(
            json!({"by":"owner","moment":"build","policy":"undo","question":null,
            "reason":"The owner undid the starting message."}),
        );
        st.stopped_at = None;
        st.stopped_step = None;
        assert_eq!(
            build(&st)["decisions"][1],
            json!({"id": "stop", "kind": "stop", "source": "owner", "answer": "undo",
                   "reason": "The owner undid the starting message."})
        );

        // A policy stop at an unanswered question is its own entry.
        st.stopped = Some(
            json!({"by":"policy","moment":"person-needed","question":"D2",
            "gates":[],"reason":"Question D2 needs a person."}),
        );
        assert_eq!(build(&st)["decisions"][1]["source"], "policy");

        // An answer `stop` to the stopping question is the only stop entry.
        st.answers
            .push(answer("not-run-tests", "stop", None, AnswerBy::Owner, 95));
        st.stopped = Some(
            json!({"by":"owner","moment":"not-run-tests","policy":"stop",
            "question":"not-run-tests","reason":"The owner chose to stop at not-run-tests."}),
        );
        let record = build(&st);
        assert_eq!(record["decisions"].as_array().unwrap().len(), 2);
        assert_eq!(record["decisions"][1]["id"], "not-run-tests");
    }

    #[test]
    fn eval_stops_and_open_runs_have_no_stop_entry() {
        let mut st = state();
        st.stopped = Some(json!({"by":"eval","moment":"handover","policy":"retry",
            "question":"handover-build","reason":"Eval stop."}));
        st.status = RunStatus::Stopped;
        st.stopped_at = Some(10);
        assert_eq!(build(&st)["decisions"], json!([]));
        st.stopped = Some(json!({"by":"owner","moment":"build","policy":"stop","question":null}));
        st.status = RunStatus::Open;
        assert_eq!(build(&st)["decisions"], json!([]));
    }

    /// A credential-shaped string, built at run time so that no committed file holds one.
    fn token() -> String {
        format!(
            "{}{}",
            ["gh", "p_"].concat(),
            "a1B2c3D4e5".repeat(4).get(..36).unwrap()
        )
    }

    #[test]
    fn refused_replies_are_scrubbed_and_cut() {
        let secret = token();
        let cleaned = clean_reply(&format!("use {secret} please"), &[]);
        assert!(!cleaned.contains(&secret), "{cleaned}");
        assert!(
            cleaned.starts_with("use ") && cleaned.ends_with(" please"),
            "{cleaned}"
        );
        let known = format!("value-{}", "x".repeat(12));
        let cleaned = clean_reply(&format!("is {known}"), &[known.as_str()]);
        assert!(!cleaned.contains(&known), "{cleaned}");

        let long = "a".repeat(REFUSED_REPLY_CHARS + 5);
        let cut = clean_reply(&long, &[]);
        assert_eq!(cut.chars().count(), REFUSED_REPLY_CHARS);
        assert!(cut.ends_with('…'));
        let exact = "b".repeat(REFUSED_REPLY_CHARS);
        assert_eq!(clean_reply(&exact, &[]), exact);

        // The record scrubs again, so a state written before scrubbing cannot leak.
        let mut st = state();
        st.refuse_reply("D1", &format!("token {secret}"), "not-an-answer", 15);
        st.answers = vec![answer("D1", "Keep", None, AnswerBy::Owner, 20)];
        let record = build(&st).to_string();
        assert!(!record.contains(&secret), "{record}");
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
