//! What a packet asks the agent to tell the owner when the turn ends (contract §7.2,
//! "Packet field: `quiet`" and "Packet field: `nextStep`").
use crate::git::Repo;
use crate::state::{Question, RunState, RunStatus, ShownFinished, ShownQuestion};
use serde_json::{Value, json};

/// The owner-text rule. Every packet that waits on the owner carries it, and so do the
/// descriptions of the `adlc_next` tool in both adapters (contract §7.2, "Packet field:
/// `nextStep`", and §8, "The `adlc_next` MCP tool").
pub const OWNER_TEXT_RULE: &str = "Every line you write in the chat reaches the owner. Write only what the packet asks you to tell them.";

/// The progress rule of both tool descriptions: the owner sees the phase, never a step count
/// whose total can grow, and gets the fixed line of each new phase (contract §7.2, "Step
/// packet" and "Packet field: `phaseIntro`").
pub const PROGRESS_RULE: &str = "To tell the owner where the run is, name the packet's stepPhase.label, never a step count. When a packet has phaseIntro, first tell the owner that line, word for word, once.";

/// The instruction sentence of a `quiet` packet.
pub(crate) const QUIET: &str = "Nothing changed for the owner, so write no message to the owner about it, unless they asked you something.";

/// The longest `nextStep` line that names the options. A longer one names only their count.
const MAX_LINE: usize = 120;

/// Which confirmation route this run's harness can show for a marked question
/// (contract §7.2, "Packet field: `nextStep`").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConfirmRoute {
    /// The harness question tool can show ADLC's confirmation prompt.
    Prompt,
    /// Only ADLC's confirmation page is available.
    Page,
    /// Neither a confirmation prompt nor a confirmation page is available.
    None,
}

impl ConfirmRoute {
    pub(crate) fn for_run(st: &RunState) -> Self {
        if crate::engine::no_approve_action(st) {
            return Self::None;
        }
        if st.capabilities.get("confirmPrompt") == Some(&true) {
            Self::Prompt
        } else if st.capabilities.get("approvalPage") == Some(&true) {
            Self::Page
        } else {
            Self::None
        }
    }
}

/// The one-line next step for the open `questions`, in packet order, or `None` without one.
/// `marked` tells whether a question waits for an `agent-question` confirmation instead of a
/// plain reply, and `route` names the available confirmation route for this run.
pub(crate) fn line(
    questions: &[Question],
    marked: impl Fn(&Question) -> bool,
    route: ConfirmRoute,
) -> Option<String> {
    let first = questions.first()?;
    let more = questions.len() - 1;
    let target = if more == 0 {
        String::new()
    } else {
        format!(" for {}", one_line(&first.id))
    };
    let then = match more {
        0 => String::new(),
        1 => " Then 1 more question.".to_string(),
        n => format!(" Then {n} more questions."),
    };
    let line = |reply: &str| format!("Next step{target}: {reply}.{then}");
    if marked(first) {
        let step = match route {
            ConfirmRoute::Prompt => "confirm it in the question tool",
            ConfirmRoute::Page => "confirm it on its confirmation page",
            ConfirmRoute::None => "wait until a confirmation route is available",
        };
        return Some(line(step));
    }
    if first.options.is_empty() {
        return Some(line("reply with your answer"));
    }
    let full = line(&format!("reply {}", choices(first)));
    if full.chars().count() <= MAX_LINE {
        return Some(full);
    }
    Some(line(&format!(
        "reply with one of its {} options",
        first.options.len()
    )))
}

/// The options as `` `a`, `b` or `c` ``.
fn choices(question: &Question) -> String {
    let labels: Vec<String> = question
        .options
        .iter()
        .map(|label| format!("`{}`", one_line(label)))
        .collect();
    match labels.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// `text` with each run of whitespace as one space, so the line stays one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The sentences that end the instruction of a packet with `nextStep`: the owner-text rule,
/// then the line.
pub(crate) fn instruction(line: &str) -> String {
    format!(" {OWNER_TEXT_RULE} End your turn with this line, word for word: {line}")
}

/// Drops the `shown` records of questions that are not open, and of `closed`: questions
/// that closed during this call, even if they opened again.
pub(crate) fn prune_shown(st: &mut RunState, closed: &[&str]) {
    let open: Vec<String> = st.questions.iter().map(|q| q.id.clone()).collect();
    st.shown_questions
        .retain(|shown| open.contains(&shown.id) && !closed.contains(&shown.id.as_str()));
}

/// Records the questions of `reply` that a packet gives `session` to show the owner, and marks
/// those that an earlier packet already gave the same session with the same text and options
/// (contract §7.2, "Packet field: `shown`"). Records of questions that are no longer open go.
pub(crate) fn mark_shown(st: &mut RunState, session: &str, reply: &mut Value) {
    prune_shown(st, &[]);
    if reply["ok"] != true || reply["waitingFor"] != "owner" {
        return;
    }
    let Some(questions) = reply["questions"].as_array() else {
        return;
    };
    let mut again = Vec::new();
    for question in questions {
        let Some(id) = question["id"]
            .as_str()
            .filter(|id| crate::answer_choice::is_planner_question(id))
        else {
            continue;
        };
        let hash = adlc_evidence::sha256(
            json!([question["text"], question["options"]])
                .to_string()
                .as_bytes(),
        );
        if st
            .shown_questions
            .iter()
            .any(|shown| shown.session == session && shown.id == id && shown.hash == hash)
        {
            again.push(id.to_string());
            continue;
        }
        st.shown_questions
            .retain(|shown| !(shown.session == session && shown.id == id));
        st.shown_questions.push(ShownQuestion {
            session: session.to_string(),
            id: id.to_string(),
            hash,
        });
    }
    if again.is_empty() {
        return;
    }
    // The sentence goes before the owner-text rule, so the instruction still ends with the
    // next-step line.
    let sentence = format!(
        "The owner already has {} from an earlier message: show {} again only if the owner asks.",
        again.join(", "),
        if again.len() == 1 { "it" } else { "them" }
    );
    let instruction = reply["instruction"].as_str().unwrap_or_default();
    let instruction = match instruction.rfind(OWNER_TEXT_RULE) {
        Some(at) => format!("{}{sentence} {}", &instruction[..at], &instruction[at..]),
        None => format!("{} {sentence}", instruction.trim_end()),
    };
    reply["instruction"] = json!(instruction);
    reply["shown"] = json!(again);
}

/// Marks a finished reply that a session already received with the same finished instruction
/// (contract §7.2, "Packet field: `quiet`"). The reply is quiet and asks the agent to show the
/// finished message and findings again only if the owner asks, and to report only what a wake
/// brought. A changed finished instruction shows again, and another session gets it once.
pub(crate) fn mark_finished(st: &mut RunState, session: &str, reply: &mut Value, repo: &Repo) {
    if reply["ok"] != true || st.status != RunStatus::Finished || !reply["step"].is_null() {
        return;
    }
    let Some(instruction) = reply["instruction"].as_str() else {
        return;
    };
    let hash = adlc_evidence::sha256(instruction.as_bytes());
    if st
        .shown_finished
        .iter()
        .any(|shown| shown.session == session && shown.hash == hash)
    {
        let mut text = "The owner already has the finished message and findings from an earlier message: show them again only if the owner asks. Report only what a wake brought.".to_string();
        if let Some(line) = crate::openchamber::packet_instruction(repo, st, None, true) {
            text.push(' ');
            text.push_str(&line);
        }
        reply["quiet"] = json!(true);
        reply["instruction"] = json!(text);
        return;
    }
    st.shown_finished.retain(|shown| shown.session != session);
    st.shown_finished.push(ShownFinished {
        session: session.to_string(),
        hash,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The OpenCode tool description is hand-written JavaScript, so this guards it against
    /// drifting from ADLC's rules; the Claude Code description is built from them.
    #[test]
    fn opencode_description_carries_the_owner_rules() {
        for rule in [OWNER_TEXT_RULE, PROGRESS_RULE] {
            assert!(crate::doctor::OPENCODE_UNDO.contains(rule), "{rule}");
        }
    }

    fn question(id: &str, options: &[&str]) -> Question {
        Question {
            id: id.into(),
            text: "Which one?".into(),
            options: options.iter().map(|o| (*o).into()).collect(),
            ..Default::default()
        }
    }

    /// Only planner questions are marked shown, and a question that closed during the call
    /// loses its mark even when it is open again.
    #[test]
    fn shown_marks_planner_questions_that_stayed_open() {
        let mut st = crate::state::tests::sample();
        st.questions = vec![question("D1", &[]), question("handover-build", &["retry"])];
        let packet = json!({"ok":true,"waitingFor":"owner","instruction":OWNER_TEXT_RULE,
            "questions":[{"id":"D1","text":"Which one?"},{"id":"handover-build","text":"Retry?"}]});
        let mut reply = packet.clone();
        mark_shown(&mut st, "s-1", &mut reply);
        assert!(reply.get("shown").is_none(), "{reply}");
        let mut reply = packet.clone();
        mark_shown(&mut st, "s-1", &mut reply);
        assert_eq!(reply["shown"], json!(["D1"]), "{reply}");
        prune_shown(&mut st, &["D1"]);
        let mut reply = packet;
        mark_shown(&mut st, "s-1", &mut reply);
        assert!(reply.get("shown").is_none(), "{reply}");
    }

    #[test]
    fn line_names_the_reply() {
        let long = "a long option label that keeps going on and on";
        let marked = Question {
            asked_by_agent: true,
            ..question("D1", &["a", "b"])
        };
        let cases: Vec<(&str, Vec<Question>, ConfirmRoute, Option<&str>)> = vec![
            (
                "handover options",
                vec![question("handover-build", &["retry", "stop"])],
                ConfirmRoute::Prompt,
                Some("Next step: reply `retry` or `stop`."),
            ),
            (
                "three options",
                vec![question("D1", &["CSV", "TSV", "JSON"])],
                ConfirmRoute::Prompt,
                Some("Next step: reply `CSV`, `TSV` or `JSON`."),
            ),
            (
                "free text",
                vec![question("D1", &[])],
                ConfirmRoute::Prompt,
                Some("Next step: reply with your answer."),
            ),
            (
                "multiple open questions",
                vec![question("D1", &["CSV\nfile", "TSV"]), question("D2", &[])],
                ConfirmRoute::Prompt,
                Some("Next step for D1: reply `CSV file` or `TSV`. Then 1 more question."),
            ),
            (
                "options longer than max line",
                vec![
                    question("D1", &[long, long, long]),
                    question("D2", &[]),
                    question("D3", &[]),
                ],
                ConfirmRoute::Prompt,
                Some("Next step for D1: reply with one of its 3 options. Then 2 more questions."),
            ),
            (
                "marked question with question tool",
                vec![marked.clone()],
                ConfirmRoute::Prompt,
                Some("Next step: confirm it in the question tool."),
            ),
            (
                "marked question with page only",
                vec![marked.clone()],
                ConfirmRoute::Page,
                Some("Next step: confirm it on its confirmation page."),
            ),
            (
                "marked question with neither route",
                vec![marked],
                ConfirmRoute::None,
                Some("Next step: wait until a confirmation route is available."),
            ),
            ("no open questions", Vec::new(), ConfirmRoute::Prompt, None),
        ];
        for (name, questions, route, expected) in cases {
            let got = line(&questions, |q| q.asked_by_agent, route);
            assert_eq!(got.as_deref(), expected, "{name}: {questions:?}");
        }
    }
}
