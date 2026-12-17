//! What a packet asks the agent to tell the owner when the turn ends (contract §7.2,
//! "Packet field: `quiet`" and "Packet field: `nextStep`").
use crate::state::Question;

/// The instruction sentence of a `quiet` packet.
pub(crate) const QUIET: &str = "Nothing changed for the owner, so write no message to the owner about it, unless they asked you something.";

/// The longest `nextStep` line that names the options. A longer one names only their count.
const MAX_LINE: usize = 120;

/// The one-line next step for the open `questions`, in packet order, or `None` without one.
/// `marked` tells whether a question waits for the confirmation page instead of a reply.
pub(crate) fn line(questions: &[Question], marked: impl Fn(&Question) -> bool) -> Option<String> {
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
        return Some(line("confirm it on its confirmation page"));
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

/// The sentence that ends the instruction of a packet with `nextStep`.
pub(crate) fn instruction(line: &str) -> String {
    format!(" End your turn with this line, word for word: {line}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(id: &str, options: &[&str]) -> Question {
        Question {
            id: id.into(),
            text: "Which one?".into(),
            options: options.iter().map(|o| (*o).into()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn line_names_the_reply() {
        let long = "a long option label that keeps going on and on";
        let marked = Question {
            asked_by_agent: true,
            ..question("D1", &["a", "b"])
        };
        let cases: Vec<(Vec<Question>, Option<&str>)> = vec![
            (
                vec![question("handover-build", &["retry", "stop"])],
                Some("Next step: reply `retry` or `stop`."),
            ),
            (
                vec![question("D1", &["CSV", "TSV", "JSON"])],
                Some("Next step: reply `CSV`, `TSV` or `JSON`."),
            ),
            (
                vec![question("D1", &[])],
                Some("Next step: reply with your answer."),
            ),
            (
                vec![question("D1", &["CSV\nfile", "TSV"]), question("D2", &[])],
                Some("Next step for D1: reply `CSV file` or `TSV`. Then 1 more question."),
            ),
            (
                vec![
                    question("D1", &[long, long, long]),
                    question("D2", &[]),
                    question("D3", &[]),
                ],
                Some("Next step for D1: reply with one of its 3 options. Then 2 more questions."),
            ),
            (
                vec![marked],
                Some("Next step: confirm it on its confirmation page."),
            ),
            (Vec::new(), None),
        ];
        for (questions, expected) in cases {
            let got = line(&questions, |q| q.asked_by_agent);
            assert_eq!(got.as_deref(), expected, "{questions:?}");
        }
    }
}
