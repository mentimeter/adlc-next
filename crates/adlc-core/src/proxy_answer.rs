//! Proxy answers for dogfood runs (contract §12, "Proxy answers"). A relayed proxy, such as
//! an advisor session, may answer an open planner question only where the run's trusted base
//! sets `humanGates.proxyAnswers` to `allowed`. The answer is recorded as `proxy`, with the
//! source it names, and never as the owner's.
use crate::{
    engine::{Engine, HANDOVER_PREFIX},
    git::Repo,
    refusal::Refusal,
    state::{AnswerBy, RunState, RunStatus},
};
use serde_json::{Map, Value, json};

/// The `source` value of an `answer` request from a proxy.
pub const SOURCE: &str = "proxy";

/// The request field that names the proxy.
pub const FIELD: &str = "proxy";

/// The most characters of a proxy name.
pub const NAME_CHARS: usize = 100;

/// Whether the run's trusted base allows proxy answers. Never the working tree, and never
/// in an eval run.
pub fn allowed_by_base(repo: &Repo, st: &RunState) -> bool {
    if st.eval {
        return false;
    }
    crate::signals::trusted_run_base(repo, st)
        .ok()
        .flatten()
        .and_then(|base| adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok())
        .and_then(|policy| policy.human_gates)
        .is_some_and(|table| table.proxy_answers_allowed)
}

fn bad_request(message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new("bad-request", message, next)
}

/// The refusal for a proxy where it may not act.
pub fn not_allowed(what: &str) -> Refusal {
    Refusal::new(
        "proxy-answer-not-allowed",
        format!(
            "A proxy answer cannot {what}. A proxy may only answer an open planner question at the questions step, and never with stop."
        ),
        "Relay the question to the owner and record the owner's own words with answer, without source. Plan approval, reopen, stop, grants, waivers and delegations stay with a person.",
    )
}

/// Checks the request fields `source` and `proxy` of an `answer` request. `Ok(None)` is an
/// ordinary answer. `Ok(Some(name))` is a proxy answer that names `name`. This check comes
/// before the run is known, so it does not read the base.
pub fn request(op: &str, obj: &Map<String, Value>) -> Result<Option<String>, Refusal> {
    let source = obj.get("source");
    let name = obj.get(FIELD);
    if op != "answer" {
        if source.and_then(Value::as_str) == Some(SOURCE) || name.is_some() {
            return Err(not_allowed(&format!("act for `{op}`")));
        }
        return Ok(None);
    }
    match source {
        None if name.is_none() => Ok(None),
        None => Err(bad_request(
            "An `answer` request with `proxy` needs `source: proxy`.",
            "Send the answer again with `source: proxy`, or without `proxy` for the owner's own words.",
        )),
        Some(Value::String(source)) if source == SOURCE => {
            let name = name.and_then(Value::as_str).map(str::trim).unwrap_or("");
            if name.is_empty()
                || name.chars().count() > NAME_CHARS
                || name.chars().any(char::is_control)
            {
                return Err(bad_request(
                    format!(
                        "A proxy answer needs `proxy`: the name of the proxy that gave it, one line of 1 to {NAME_CHARS} characters."
                    ),
                    "Send the answer again with `proxy` set to the proxy's name, such as `advisor session`.",
                ));
            }
            let known = adlc_evidence::known_from_env();
            let known: Vec<_> = known.iter().map(String::as_str).collect();
            Ok(Some(adlc_evidence::scrub(name, &known)))
        }
        // Only the core's own routes record any other source, such as `prompt` for the native
        // question hook. An agent request with one would pass for that route in the log.
        Some(_) => Err(bad_request(
            "An `answer` request cannot set `source`: only the core records where an answer came from.",
            "Send the answer again without `source`.",
        )),
    }
}

impl Engine {
    /// Refuses a proxy answer unless the trusted base allows it and the question is an open
    /// planner question at the `questions` step, and the chosen answer is not `stop`.
    pub(crate) fn check_proxy_answer(
        &self,
        st: &RunState,
        repo: &Repo,
        id: &str,
        text: &str,
    ) -> Result<(), Refusal> {
        if !allowed_by_base(repo, st) {
            return Err(Refusal::new(
                "proxy-answer-off",
                "The run's trusted base does not allow proxy answers (humanGates.proxyAnswers).",
                "Relay the question to the owner and record the owner's own words with answer, without source. To allow proxy answers in a dogfood repository, a maintainer sets humanGates.proxyAnswers to allowed in .adlc/config.json on the base branch.",
            ));
        }
        if id.starts_with("approval-") {
            return Err(not_allowed("approve a plan"));
        }
        if id.starts_with(HANDOVER_PREFIX) {
            return Err(not_allowed("answer a handover"));
        }
        if st.status != RunStatus::Open
            || self.open_step(st, repo).is_none_or(|s| s.id != "questions")
            || !planner_question(repo, st, id)
        {
            return Err(not_allowed(&format!("answer `{id}`")));
        }
        if text.trim().eq_ignore_ascii_case("stop") {
            return Err(not_allowed("stop the run"));
        }
        Ok(())
    }
}

/// Whether `id` is an open question that the planner's checked `questions.json` lists.
fn planner_question(repo: &Repo, st: &RunState, id: &str) -> bool {
    let Some(open) = st.questions.iter().find(|q| q.id == id) else {
        return false;
    };
    let Ok(plan) = adlc_ticket::plan::check_plan(
        &repo.top,
        &st.run,
        &adlc_ticket::program::Lookup::from_env(&repo.top),
    ) else {
        return false;
    };
    adlc_ticket::plan::questions(&plan).is_ok_and(|planned| {
        planned
            .iter()
            .any(|p| p.id == open.id && p.text == open.text && p.options == open.options)
    })
}

/// The proxy answers of the run, each with the source it names.
pub fn answers(st: &RunState) -> Vec<Value> {
    st.answers
        .iter()
        .filter(|a| a.by == AnswerBy::Proxy)
        .map(|a| {
            json!({
                "question": a.question,
                "text": a.text,
                "proxy": st.proxy_sources.get(&a.question),
                "at": a.at,
            })
        })
        .collect()
}

/// The mark on the approval request and on every reply that shows the run's answers. Empty
/// when no proxy answered.
pub fn notice(st: &RunState) -> String {
    let lines: Vec<String> = st
        .answers
        .iter()
        .filter(|a| a.by == AnswerBy::Proxy)
        .map(|a| {
            format!(
                "- {}: {} (by proxy {}, not the owner)",
                a.question,
                a.text,
                st.proxy_sources
                    .get(&a.question)
                    .map_or("unknown", String::as_str)
            )
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!("\n\n#### Answered by a proxy\n{}", lines.join("\n"))
}
