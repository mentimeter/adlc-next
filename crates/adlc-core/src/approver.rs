//! The model approver of the human gate policy (contract §7.2, "Policy answers", and
//! §7.4).
//!
//! The rules run first. Only a decision that a person's grant opens reaches the model
//! approver, and only its exact `approve` settles it. Every other outcome leaves the
//! question for a person. The approver reads one packet and nothing else.
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState},
};
use adlc_models::{Provider, ProviderError, Role};
use serde_json::{Value, json};
use std::time::Instant;

/// The approver of a decision that the model approved after the rules.
pub(crate) const MODEL: &str = "model";

/// The largest serialized packet that the approver reads.
pub(crate) const PACKET_LIMIT: usize = 64 * 1024;

/// What the model approver decided, or why a person decides instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Approve,
    /// No time is left in this `done`: the next `done` asks again.
    Later,
    /// A person decides. The cause names why, without the model's text.
    Escalate(&'static str),
}

/// The reply schema: exactly one `decision`.
fn schema() -> Value {
    json!({
        "type":"object",
        "properties":{"decision":{"type":"string","enum":["approve","escalate"]}},
        "required":["decision"],"additionalProperties":false
    })
}

/// Reads the approver's reply. Only `{"decision":"approve"}` approves.
pub(crate) fn verdict(answer: &Value) -> Verdict {
    match answer
        .as_object()
        .filter(|object| object.len() == 1)
        .and_then(|object| object.get("decision"))
        .and_then(Value::as_str)
    {
        Some("approve") => Verdict::Approve,
        Some("escalate") => Verdict::Escalate("escalate"),
        _ => Verdict::Escalate("invalid-answer-shape"),
    }
}

/// Asks the model approver about one decision. The models config comes from the run's
/// base commit only, never from the working tree. Any failure is an escalation.
pub(crate) fn decide(
    repo: &Repo,
    st: &RunState,
    provider: Option<&dyn Provider>,
    deadline: Instant,
    packet: &Value,
) -> Verdict {
    let Some(provider) = provider else {
        return Verdict::Escalate("no-provider");
    };
    let config = match crate::signals::run_base_config(repo, st) {
        Ok(config) => config.map(|value| value.to_string()),
        Err(_) => return Verdict::Escalate("config"),
    };
    let Ok(models) = adlc_models::ModelsConfig::from_config_json(config.as_deref()) else {
        return Verdict::Escalate("config");
    };
    let planner = adlc_models::resolve(&models, &Role::Planner);
    let Ok(mut resolution) = adlc_models::resolve_approver(&models, &planner) else {
        return Verdict::Escalate("planner-family");
    };
    resolution.timeout = resolution
        .timeout
        .min(deadline.saturating_duration_since(Instant::now()));
    if resolution.timeout.is_zero() {
        return Verdict::Later;
    }
    let text = packet.to_string();
    if text.len() > PACKET_LIMIT {
        return Verdict::Escalate("packet-too-large");
    }
    let spend = state::run_dir(&repo.common_dir, &st.run).join("spend.jsonl");
    match adlc_models::call::call_role(
        provider,
        &resolution,
        "approver",
        &text,
        schema(),
        Some(&spend),
    ) {
        Ok(reply) => verdict(&reply.answer),
        Err(ProviderError::BadReply { .. }) => Verdict::Escalate("bad-reply"),
        Err(ProviderError::Spend { .. }) => Verdict::Escalate("spend-record-failed"),
        Err(_) => Verdict::Escalate("provider-call-failed"),
    }
}

/// Whether the model approver already escalated `question` in this run. An escalation
/// is final: the question stays with a person, and the core asks the model no more. A
/// log that exists but cannot be read counts as an escalation, so a damaged log never
/// gives the model a second answer.
pub(crate) fn escalated(repo: &Repo, st: &RunState, question: &str) -> bool {
    let log = match std::fs::read_to_string(
        state::run_dir(&repo.common_dir, &st.run).join("log.jsonl"),
    ) {
        Ok(log) => log,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    log.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|event| event["event"] == "policy-escalated" && event["question"] == question)
}

/// Logs an escalation. The log names the cause, never the model's text. The log makes
/// the escalation final, so a failed write is an error: the caller leaves the question
/// with a person and refuses.
pub(crate) fn log_escalation(
    repo: &Repo,
    st: &RunState,
    question: &str,
    gates: &[String],
    cause: &str,
) -> Result<(), Refusal> {
    state::append_log(
        &state::run_dir(&repo.common_dir, &st.run),
        &json!({"ts":crate::engine::now_millis(),"event":"policy-escalated","question":question,"gates":gates,"approver":MODEL,"cause":cause}),
    )
    .map_err(|error| {
        Refusal::new(
            "state-io",
            format!("The model approver escalated {question} to a person, but the run log cannot record it: {error}. The question waits for a person."),
            "Make log.jsonl in the run folder writable, then call done.",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A started run in a new repository.
    fn run(label: &str) -> (crate::testutil::Scratch, Repo, RunState) {
        let top = crate::testutil::temp_repo(label);
        let engine = crate::engine::Engine::new(top.to_path_buf(), crate::steps::stubs());
        let packet =
            engine.handle(&json!({"op":"start","session":"owner","request":"Export rows"}));
        let run = packet["run"].as_str().unwrap_or_else(|| panic!("{packet}"));
        let repo = crate::git::discover(&top).unwrap();
        let st = state::load(&repo.common_dir, run).unwrap();
        (top, repo, st)
    }

    #[test]
    fn an_escalation_is_final_even_when_the_log_cannot_be_read_or_written() {
        let (_scratch, repo, st) = run("approver-log");
        let log = state::run_dir(&repo.common_dir, &st.run).join("log.jsonl");
        assert!(!escalated(&repo, &st, "approval-0123456789ab"));
        log_escalation(&repo, &st, "approval-0123456789ab", &[], "escalate").unwrap();
        assert!(escalated(&repo, &st, "approval-0123456789ab"));
        assert!(!escalated(&repo, &st, "review-decision"));
        // A log that cannot be read counts as an escalation of every question, and a
        // failed write is an error.
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();
        assert!(escalated(&repo, &st, "review-decision"));
        let error = log_escalation(&repo, &st, "review-decision", &[], "escalate").unwrap_err();
        assert_eq!(error.code, "state-io");
        // Without a log, nothing was escalated yet.
        std::fs::remove_dir(&log).unwrap();
        assert!(!escalated(&repo, &st, "review-decision"));
    }

    #[test]
    fn only_an_exact_approve_approves() {
        assert_eq!(verdict(&json!({"decision":"approve"})), Verdict::Approve);
        assert_eq!(
            verdict(&json!({"decision":"escalate"})),
            Verdict::Escalate("escalate")
        );
        for answer in [
            json!({"decision":"Approve"}),
            json!({"decision":"approve "}),
            json!({"decision":"yes"}),
            json!({"decision":true}),
            json!({"decision":"approve","reason":"Looks fine."}),
            json!({"answer":"approve"}),
            json!("approve"),
            json!(["approve"]),
            json!({}),
            Value::Null,
        ] {
            assert_eq!(
                verdict(&answer),
                Verdict::Escalate("invalid-answer-shape"),
                "{answer}"
            );
        }
    }
}
