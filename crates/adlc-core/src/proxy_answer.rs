//! Proxy answers (contract §12, "Proxy answers"). A relayed proxy, such as an advisor
//! session, may answer an open planner question. The answer is recorded as `proxy`, with the
//! source it names, and never as the owner's. Eval runs never take one.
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

/// The request field that holds the proxy's own note on its answer, such as a condition it
/// adds to an option. It is the proxy's words, never the owner's, so it never goes in `reply`.
pub const NOTE_FIELD: &str = "proxyNote";

/// The most characters of a proxy note.
pub const NOTE_CHARS: usize = 500;

/// Whether the run takes proxy answers. Eval runs never take one.
pub fn allowed(st: &RunState) -> bool {
    !st.eval
}

/// The packet note at the `questions` step for a run whose adapter is Claude Code: how to
/// send a proxy answer through the `adlc_next` tool. It leads the instruction, and it keeps
/// the owner's route for every question that no proxy answers.
pub const TOOL_NOTE: &str = "A relayed proxy, such as an advisor session, may answer an open planner question in place of the owner. Send its answer with the adlc_next tool: action answer, the question id as question, the proxy's answer as text, and the proxy's name as proxy. Put the proxy's own words, such as a condition it adds to an option, in proxyNote, never in reply: reply holds only the owner's words. Only the tool can send a proxy answer: the shell answer verb cannot. The core records it as the proxy's answer, never the owner's. A proxy answer never approves a plan, stops the run, grants, waives or delegates; those stay with the owner. For everything else, never answer for the owner: relay each question that no proxy answers to the owner, as follows.";

/// The packet note for the same run under an adapter without the `proxy` field, such as
/// OpenCode.
pub const NO_TOOL_NOTE: &str = " Only the Claude Code adlc_next tool can send a proxy answer. This harness's tool and the shell answer verb cannot, so relay each question to the owner.";

/// Where [`packet_note`] goes in the instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotePlace {
    /// Before the rest of the instruction: the proxy route comes first.
    Lead,
    /// After the rest of the instruction.
    Tail,
}

/// The note on a proxy answer for the packet of `step`, or `None`. It shows only at the
/// `questions` step of an open run, with an open planner question, outside an eval run. It
/// changes no rule: the core checks every proxy answer again.
pub(crate) fn packet_note(
    repo: &Repo,
    st: &RunState,
    step: &str,
) -> Option<(NotePlace, &'static str)> {
    if st.eval || st.status != RunStatus::Open || step != "questions" {
        return None;
    }
    let open = st.questions.iter().any(|q| {
        !q.id.starts_with("approval-")
            && !q.id.starts_with(HANDOVER_PREFIX)
            && planner_question(repo, st, &q.id)
    });
    if !open || !allowed(st) {
        return None;
    }
    Some(if crate::engine::no_approve_action(st) {
        (NotePlace::Lead, TOOL_NOTE)
    } else {
        (NotePlace::Tail, NO_TOOL_NOTE)
    })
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
    let note = obj.get(NOTE_FIELD);
    if op != "answer" {
        if source.and_then(Value::as_str) == Some(SOURCE) || name.is_some() || note.is_some() {
            return Err(not_allowed(&format!("act for `{op}`")));
        }
        return Ok(None);
    }
    match source {
        None if name.is_none() && note.is_none() => Ok(None),
        None if name.is_none() => Err(bad_request(
            format!("Only a proxy answer takes `{NOTE_FIELD}`."),
            format!(
                "Send the answer again without `{NOTE_FIELD}`. The owner's own words go in reply."
            ),
        )),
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
            // `reply` holds the owner's own words. A proxy is not the owner.
            if obj.get("reply").is_some_and(|reply| !reply.is_null()) {
                return Err(bad_request(
                    "A proxy answer cannot carry `reply`: reply holds only the owner's own words.",
                    format!(
                        "Send the answer again without reply. Put the proxy's own words, such as a condition it adds, in `{NOTE_FIELD}`."
                    ),
                ));
            }
            checked_note(obj)?;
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

/// The proxy's note of a proxy answer request, checked and scrubbed: one line of 1 to
/// [`NOTE_CHARS`] characters. `Ok(None)` when the request has none.
pub fn note(obj: &Map<String, Value>) -> Result<Option<String>, Refusal> {
    checked_note(obj)
}

fn checked_note(obj: &Map<String, Value>) -> Result<Option<String>, Refusal> {
    let Some(value) = obj.get(NOTE_FIELD) else {
        return Ok(None);
    };
    let note = value.as_str().map(str::trim).unwrap_or("");
    if note.is_empty() || note.chars().count() > NOTE_CHARS || note.chars().any(char::is_control) {
        return Err(bad_request(
            format!(
                "`{NOTE_FIELD}` must be the proxy's own note, one line of 1 to {NOTE_CHARS} characters."
            ),
            format!("Send the answer again with a shorter one-line `{NOTE_FIELD}`, or without it."),
        ));
    }
    let known = adlc_evidence::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    Ok(Some(adlc_evidence::scrub(note, &known)))
}

impl Engine {
    /// Refuses a proxy answer unless the question is an open planner question at the
    /// `questions` step and the chosen answer is not `stop`.
    pub(crate) fn check_proxy_answer(
        &self,
        st: &RunState,
        repo: &Repo,
        id: &str,
        text: &str,
    ) -> Result<(), Refusal> {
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
        st.folder(),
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
            let mut value = json!({
                "question": a.question,
                "text": a.text,
                "proxy": st.proxy_sources.get(&a.question),
                "at": a.at,
            });
            if let Some(note) = st.proxy_notes.get(&a.question) {
                value[NOTE_FIELD] = json!(note);
            }
            value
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
            let note = st
                .proxy_notes
                .get(&a.question)
                .map(|note| format!("; the proxy's note, in its own words: \"{note}\""))
                .unwrap_or_default();
            format!(
                "- {}: {} (by proxy {}, not the owner{note})",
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
