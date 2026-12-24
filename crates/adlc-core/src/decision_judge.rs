//! The judge's choices that replace an owner question: the long chat at `start` and the
//! blocker report at `done` (contract §7.2, "A long chat at `start`" and "Refusals").
//!
//! The core writes the question as a packet, and the harness judge returns one JSON object
//! with a `verdict` and a `reason`. The core checks the reply itself. A reply that is not one
//! such object counts as no answer, and the caller takes its fallback.

use serde_json::Value;

/// The verdicts for a blocker report, in the order of [`blocker_packet`].
pub(crate) const BLOCKER_VERDICTS: &[&str] = &["complete", "agent-fix", "owner-needed"];

/// The verdicts for a long chat, in the order of [`long_chat_packet`].
pub(crate) const LONG_CHAT_VERDICTS: &[&str] = &["fresh", "here"];

/// The longest reason that the core keeps from a reply, in characters.
const REASON_LIMIT: usize = 500;

/// One checked reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub(crate) verdict: &'static str,
    pub(crate) reason: String,
    /// Optional owner-message parts from a blocker verdict, each cut to 200 characters.
    pub(crate) headline: Option<String>,
    pub(crate) why: Option<String>,
    pub(crate) tried: Option<String>,
}

/// The longest headline, why or tried text that a blocker verdict gives.
const OWNER_PART_LIMIT: usize = 200;

/// The verdict of `reply` when it is one JSON object with a `verdict` from `allowed` and a
/// nonempty `reason`. A code fence around the object is allowed. Every other reply is `None`.
pub(crate) fn parse(reply: &str, allowed: &[&'static str]) -> Option<Verdict> {
    let text = reply.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .and_then(|rest| rest.trim_end().strip_suffix("```"))
        .unwrap_or(text)
        .trim();
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let blocker = allowed.contains(&"agent-fix");
    let allowed_key = |key: &str| {
        key == "verdict"
            || key == "reason"
            || (blocker && matches!(key, "headline" | "why" | "tried"))
    };
    if object.keys().any(|key| !allowed_key(key)) {
        return None;
    }
    let verdict = object.get("verdict")?.as_str()?;
    let verdict = *allowed.iter().find(|allowed| **allowed == verdict)?;
    let reason = object.get("reason")?.as_str()?.trim();
    if reason.is_empty() || reason.chars().any(|c| c.is_control() && c != '\n') {
        return None;
    }
    let part = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| text.chars().take(OWNER_PART_LIMIT).collect::<String>())
    };
    Some(Verdict {
        verdict,
        reason: reason.chars().take(REASON_LIMIT).collect(),
        headline: part("headline"),
        why: part("why"),
        tried: part("tried"),
    })
}

/// The packet that asks whether a blocker report at `step` needs the owner. `refusal` is the
/// saved refusal of the step, and `report` is the agent's report.
/// `fallback` marks the packet of the cheap fallback judge, so it differs from the first.
pub(crate) fn blocker_packet(
    step: &str,
    refusal: Option<&str>,
    report: &str,
    fallback: bool,
) -> String {
    let refusal = refusal.unwrap_or("(none)");
    let fallback = if fallback {
        " A previous judge gave no usable answer. This is the cheap fallback."
    } else {
        ""
    };
    let plan = if step == "plan" {
        "At `plan`, a question about what to build belongs in the planner's own questions, so it is `agent-fix`. \
         A refusal of a file that the core writes and the planner may not change, which no plan-file change fixes, is `owner-needed`.\n\n"
    } else {
        ""
    };
    format!(
        "You sort a blocker report for adlc-next. The agent at step `{step}` stopped and wrote the report below.{fallback} \
         Decide who acts next. Do not run commands and do not change files.\n\n\
         Return only one JSON object: {{\"verdict\": \"...\", \"reason\": \"...\"}}. The reason is one or two plain sentences. \
         With `owner-needed`, you may also give \"headline\", \"why\" and \"tried\", each at most 200 characters.\n\n\
         Verdicts:\n\
         - `complete`: the report says that the work of the step is done, or nothing blocks it. The core then runs the step's checks.\n\
         - `agent-fix`: the agent can remove the blocker itself, for example by changing code, a test, a check command or a file in the repository. The core then gives the work back to the agent with your reason.\n\
         - `owner-needed`: only the owner can act. The report needs a decision that changes the approved plan, or the owner's authority: signing, credentials, network routes, accounts or tracked configuration outside the change. The core then asks the owner.\n\n\
         Choose `owner-needed` only when the report names such a decision or authority. A `Decide:` line that asks for nothing is not a decision.\n\n\
         {plan}The last refusal at the step:\n\n<<<refusal\n{refusal}\nrefusal>>>\n\n\
         The report:\n\n<<<report\n{report}\nreport>>>\n"
    )
}

/// The packet that asks whether a run in a long chat starts in a fresh session.
pub(crate) fn long_chat_packet(request: Option<&str>, has_context: bool, fallback: bool) -> String {
    let request = match request {
        Some(request) => format!("The request:\n\n<<<request\n{request}\nrequest>>>"),
        None => "No request was given: check the branch's commits.".to_string(),
    };
    let context = if has_context {
        "The agent passed context from this chat."
    } else {
        "The agent passed no context from this chat."
    };
    let fallback = if fallback {
        " A previous judge gave no usable answer. This is the cheap fallback."
    } else {
        ""
    };
    let threshold = crate::long_chat::LONG_CHAT_TOKENS;
    format!(
        "You choose where an adlc-next run starts. The chat holds at least {threshold} tokens, and each later call of the run rereads them.{fallback} \
         The harness can open a fresh session and send it the request without the owner. Do not run commands and do not change files.\n\n\
         Return only one JSON object: {{\"verdict\": \"...\", \"reason\": \"...\"}}. The reason is one or two plain sentences.\n\n\
         Verdicts:\n\
         - `fresh`: start in a fresh session. The agent writes a short summary of what this chat agreed, and the fresh session starts from the request and that summary.\n\
         - `here`: start in this chat. Choose it when the run needs details of this chat that a short summary cannot carry.\n\n\
         {context}\n\n\
         {request}\n"
    )
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    /// The decision-judge vectors (contract §7.2, "Refusals" and "A long chat at `start`").
    #[test]
    fn decision_judge_vectors() {
        let text = include_str!("../../../conformance/vectors/run-state/decision-judge.jsonl");
        for line in text.lines() {
            let v: Value = serde_json::from_str(line).unwrap();
            let id = v["id"].as_str().unwrap();
            let allowed = match v["question"].as_str().unwrap() {
                "blocker" => super::BLOCKER_VERDICTS,
                _ => super::LONG_CHAT_VERDICTS,
            };
            let parsed = super::parse(v["reply"].as_str().unwrap(), allowed);
            assert_eq!(
                parsed.as_ref().map(|parsed| parsed.verdict),
                v["expect"]["verdict"].as_str(),
                "{id}: {parsed:?}"
            );
            for key in ["headline", "why", "tried"] {
                if let Some(want) = v["expect"].get(key) {
                    let got = parsed.as_ref().and_then(|parsed| match key {
                        "headline" => parsed.headline.as_deref(),
                        "why" => parsed.why.as_deref(),
                        _ => parsed.tried.as_deref(),
                    });
                    assert_eq!(got, want.as_str(), "{id}: {key}");
                }
            }
        }
    }
}
