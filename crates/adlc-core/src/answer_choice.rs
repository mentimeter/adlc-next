//! Reads an owner's reply to a question with options (contract 7.2).
//!
//! A reply picks an option by its text, or, for planner questions, by its
//! number counted from 1 in the packet's order. A planner question also takes
//! any other non-empty text: the agent submits what the owner means, and the
//! planner applies it. Core questions keep their typed words, so a loose reply
//! never retries, stops or approves.
//!
//! A `multiple` planner question takes a list of option texts or numbers, such
//! as `1, 3` or `CSV and JSON`. The core records the chosen options in option
//! order, one per line.

use crate::{refusal::Refusal, state::Question};

/// What the core records for one answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Chosen {
    /// The answer: the owner's text, or the option a number picked.
    pub text: String,
    /// The owner's own words, kept when a number picked the option.
    pub reply: Option<String>,
}

/// Replies that agree or disagree without naming an option.
const UNCLEAR: &[&str] = &[
    "yes",
    "y",
    "yeah",
    "yep",
    "yup",
    "no",
    "n",
    "nope",
    "ok",
    "okay",
    "k",
    "sure",
    "fine",
    "agreed",
    "agree",
    "correct",
    "right",
    "both",
    "either",
    "neither",
    "whatever",
    "sounds good",
    "go ahead",
    "do it",
    "that one",
    "this one",
];

pub(crate) fn resolve(question: &Question, text: &str) -> Result<Chosen, Refusal> {
    let options = &question.options;
    let as_written = Chosen {
        text: text.to_string(),
        reply: None,
    };
    let reply = text.trim();
    if question.multiple
        && is_planner_question(&question.id)
        && let Some(picked) = picks(options, reply)
    {
        let list: Vec<&str> = picked.iter().map(|&i| options[i].as_str()).collect();
        let list = list.join("\n");
        let reply = (list != text).then(|| text.to_string());
        return Ok(Chosen { text: list, reply });
    }
    if options.is_empty()
        || options
            .iter()
            .any(|o| o.to_lowercase() == reply.to_lowercase())
    {
        return Ok(as_written);
    }
    if is_planner_question(&question.id) {
        match selection(&question.id, reply) {
            Some(Selection::Number(n)) => return pick(question, reply, text, n),
            Some(Selection::Twice) => {
                return Err(unclear(
                    format!("`{reply}` names {} more than once.", question.id),
                    question,
                ));
            }
            Some(Selection::Elsewhere) => {
                return Err(Refusal::new(
                    "not-an-answer",
                    format!("`{reply}` does not answer {}.", question.id),
                    format!(
                        "Submit this reply only for the questions it names. Ask the owner about {} separately. The question stays open.",
                        question.id
                    ),
                ));
            }
            None => {}
        }
        if reply.is_empty() {
            return Err(Refusal::new(
                "not-an-answer",
                format!("An empty reply does not answer {}.", question.id),
                format!(
                    "Ask the owner about {} again. The question stays open.",
                    question.id
                ),
            ));
        }
        return Ok(as_written);
    }
    // A handover answer may give a reason after its option word, such as `retry — the cache
    // was stale` (contract §7.2, "Handover answers"). The owner's words stay with the answer.
    if question.id.starts_with("handover-")
        && let Some(option) = leading_option(options, reply)
    {
        return Ok(Chosen {
            text: option.to_string(),
            reply: Some(text.to_string()),
        });
    }
    let word = reply
        .trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace())
        .to_lowercase();
    if UNCLEAR.contains(&word.as_str()) {
        return Err(unclear(
            format!("`{reply}` does not pick one of the options."),
            question,
        ));
    }
    Err(Refusal::new(
        "not-an-answer",
        format!("`{reply}` is not one of the options."),
        format!(
            "Reply to what the owner wrote first, then ask again; the reply must be one of: {}. The question stays open.",
            options.join(", ")
        ),
    ))
}

/// The option whose word starts `reply`, followed by a separator before the reason: a dash,
/// colon, comma, semicolon, period or opening bracket. A reply that names a second option after
/// it picks none.
fn leading_option<'a>(options: &'a [String], reply: &str) -> Option<&'a str> {
    let lower = reply.to_lowercase();
    let word_end = |rest: &str| {
        rest.chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && c != '-' && c != '_')
    };
    let separated = |rest: &str| {
        let rest = rest.trim_start();
        rest.starts_with(['—', '–', ':', ',', ';', '.', '('])
            || (rest.starts_with('-') && rest[1..].starts_with(char::is_whitespace))
    };
    let option = options
        .iter()
        .filter(|o| !o.is_empty())
        .filter(|o| {
            lower
                .strip_prefix(&o.to_lowercase())
                .is_some_and(|rest| word_end(rest) && separated(rest))
        })
        .max_by_key(|o| o.len())?;
    let rest = &lower[option.len()..];
    let names_another = options.iter().filter(|o| *o != option).any(|other| {
        let other = other.to_lowercase();
        rest.match_indices(&other).any(|(at, _)| {
            let before = rest[..at].chars().next_back();
            before.is_none_or(|c| !c.is_alphanumeric() && c != '-' && c != '_')
                && word_end(&rest[at + other.len()..])
        })
    });
    (!names_another).then_some(option.as_str())
}

/// Refuse only when both fields unambiguously name different options.
pub(crate) fn check_reply(
    question: &Question,
    text: &str,
    reply: Option<&str>,
) -> Result<(), Refusal> {
    let named = |words: &str| {
        let words = words.trim();
        if question.multiple && is_planner_question(&question.id) {
            return picks(&question.options, words);
        }
        if let Some(i) = question
            .options
            .iter()
            .position(|o| o.eq_ignore_ascii_case(words))
        {
            return Some([i].into_iter().collect::<std::collections::BTreeSet<_>>());
        }
        if is_planner_question(&question.id)
            && !question.options.iter().any(|o| starts_with_number(o))
            && let Some(Selection::Number(n)) = selection(&question.id, words)
            && (1..=question.options.len()).contains(&n)
        {
            return Some([n - 1].into_iter().collect());
        }
        None
    };
    if let Some(reply) = reply
        && let (Some(text_pick), Some(reply_pick)) = (named(text), named(reply))
        && text_pick != reply_pick
    {
        return Err(Refusal::new(
            "answer-mismatch",
            format!(
                "The answer and the owner's words name different options for {}.",
                question.id
            ),
            format!(
                "Do not choose for the owner. Ask which option they mean: {}. Submit their reply word for word. The question stays open.",
                numbered(&question.options)
            ),
        ));
    }
    Ok(())
}

/// The owner's own words to keep beside the answer. The agent's `reply` wins
/// over a number's reply. Words equal to the recorded answer add nothing.
pub(crate) fn owner_reply(chosen: &Chosen, words: Option<&str>) -> Option<String> {
    match words.filter(|words| !words.trim().is_empty()) {
        Some(words) if words != chosen.text => Some(words.to_string()),
        Some(_) => None,
        None => chosen.reply.clone(),
    }
}

fn pick(question: &Question, reply: &str, text: &str, n: usize) -> Result<Chosen, Refusal> {
    let options = &question.options;
    if options.iter().any(|o| starts_with_number(o)) {
        return Err(Refusal::new(
            "unclear-answer",
            format!(
                "`{reply}` could mean option {n} or an option whose text starts with a number."
            ),
            format!(
                "Do not choose for the owner. Ask them to reply with the option's text: {}. Submit their reply word for word. The question stays open.",
                options.join(", ")
            ),
        ));
    }
    let Some(option) = n.checked_sub(1).and_then(|i| options.get(i)) else {
        return Err(Refusal::new(
            "not-an-answer",
            format!(
                "{} has no option {n}; it has {}.",
                question.id,
                options.len()
            ),
            format!(
                "Ask the owner again, with the options numbered from 1: {}. The question stays open.",
                numbered(options)
            ),
        ));
    };
    Ok(Chosen {
        text: option.clone(),
        reply: Some(text.to_string()),
    })
}

/// The options that a reply to a `multiple` question picks: option texts, matched
/// without regard to case, or numbers from 1, separated by `,`, `;`, a line break,
/// `and` or `&`. The longest option text wins, so a text with a comma still matches.
/// `None` when any part of the reply is not an option, or when a number could also
/// be the start of an option's text.
pub(crate) fn picks(options: &[String], reply: &str) -> Option<std::collections::BTreeSet<usize>> {
    let numbers = !options.iter().any(|o| starts_with_number(o));
    let mut chosen = std::collections::BTreeSet::new();
    let mut rest = reply.trim();
    while !rest.is_empty() {
        let label = options
            .iter()
            .enumerate()
            .filter(|(_, option)| {
                rest.get(..option.len())
                    .is_some_and(|head| head.to_lowercase() == option.to_lowercase())
                    && !rest[option.len()..].starts_with(char::is_alphanumeric)
            })
            .max_by_key(|(_, option)| option.len());
        if let Some((i, option)) = label {
            chosen.insert(i);
            rest = &rest[option.len()..];
        } else {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let n: usize = rest[..digits].parse().ok().filter(|_| numbers)?;
            if !(1..=options.len()).contains(&n) {
                return None;
            }
            chosen.insert(n - 1);
            rest = &rest[digits..];
        }
        let after = rest.trim_start();
        if after.is_empty() {
            break;
        }
        // A line break is a separator, though trim_start already removed it.
        let line_break = rest[..rest.len() - after.len()].contains('\n');
        let after = after
            .strip_prefix([',', ';', '&'])
            .map(str::trim_start)
            .unwrap_or(after);
        let after = after
            .strip_prefix("and ")
            .or_else(|| after.strip_prefix("AND "))
            .unwrap_or(after);
        if after.len() == rest.trim_start().len() && !line_break {
            return None;
        }
        rest = after.trim_start();
    }
    (!chosen.is_empty()).then_some(chosen)
}

fn unclear(message: String, question: &Question) -> Refusal {
    Refusal::new(
        "unclear-answer",
        message,
        format!(
            "Do not choose for the owner. Ask which option they mean: {}. Submit their reply word for word. The question stays open.",
            numbered(&question.options)
        ),
    )
}

fn numbered(options: &[String]) -> String {
    options
        .iter()
        .enumerate()
        .map(|(i, o)| format!("{}. {o}", i + 1))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Planner questions are `D<n>`. Core questions such as handovers keep their
/// typed words, so a number never stops a run.
pub(crate) fn is_planner_question(id: &str) -> bool {
    id.strip_prefix('D')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `answer` takes this question in `answers` (contract §7.2, "Several answers in one
/// call"). Its answer changes only the run state, which a refused batch puts back: a planner
/// question, or the core's `pr-description`. Any other core question goes in its own call.
pub(crate) fn in_batch(id: &str) -> bool {
    is_planner_question(id) || id == crate::pull_request_step::DESCRIPTION_QUESTION
}

fn starts_with_number(option: &str) -> bool {
    option
        .trim_start()
        .starts_with(|c: char| c.is_ascii_digit())
}

#[derive(Debug, PartialEq, Eq)]
enum Selection {
    Number(usize),
    /// The reply names this question twice with different numbers.
    Twice,
    /// A list of numbered selections that leaves this question out.
    Elsewhere,
}

/// `2`, `option 2`, `#2`, or a list such as `D1 2, D2 1`, optionally after a
/// lead-in ending in `:`. Every item of a list must be a numbered selection.
fn selection(id: &str, reply: &str) -> Option<Selection> {
    if let Some(n) = number(reply) {
        return Some(Selection::Number(n));
    }
    let items = items(reply).or_else(|| {
        let (lead, rest) = reply.split_once(':')?;
        (!lead.trim().is_empty() && item(lead).is_none())
            .then(|| items(rest))
            .flatten()
    })?;
    let mut found = None;
    for (item_id, n) in items {
        if item_id.eq_ignore_ascii_case(id) {
            match found {
                Some(seen) if seen != n => return Some(Selection::Twice),
                _ => found = Some(n),
            }
        }
    }
    Some(found.map_or(Selection::Elsewhere, Selection::Number))
}

fn items(text: &str) -> Option<Vec<(String, usize)>> {
    let items: Option<Vec<_>> = text
        .split([',', ';', '\n'])
        .flat_map(|part| part.split(" and "))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(item)
        .collect();
    items.filter(|items| !items.is_empty())
}

/// `D1 2`, `D1: 2`, `d1=2` or `D1 - 2`.
fn item(text: &str) -> Option<(String, usize)> {
    let text = text.trim();
    let rest = text.strip_prefix(['D', 'd'])?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let (id, rest) = text.split_at(1 + digits);
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '=' | '-'));
    if rest.len() == text.len() - id.len() {
        return None;
    }
    Some((id.to_ascii_uppercase(), number(rest)?))
}

fn number(text: &str) -> Option<usize> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let text = lower
        .strip_prefix("option")
        .map(str::trim_start)
        .or_else(|| lower.strip_prefix('#'))
        .unwrap_or(&lower);
    let text = text
        .strip_prefix('(')
        .unwrap_or(text)
        .trim_end_matches(['.', ')']);
    (!text.is_empty() && text.len() <= 3 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(id: &str, options: &[&str]) -> Question {
        Question {
            id: id.into(),
            text: "Which format?".into(),
            options: options.iter().map(|o| o.to_string()).collect(),
            recommended: None,
            reason: None,
            ..Default::default()
        }
    }

    fn chosen(id: &str, options: &[&str], reply: &str) -> Chosen {
        resolve(&question(id, options), reply).unwrap()
    }

    fn code(id: &str, options: &[&str], reply: &str) -> &'static str {
        resolve(&question(id, options), reply).unwrap_err().code
    }

    #[test]
    fn a_handover_answer_may_give_a_reason_after_its_option_word() {
        let options = ["retry", "revise-plan", "stop"];
        // (question, reply, picked option or None when refused)
        let rows = [
            (
                "handover-build",
                "retry — the cache was stale",
                Some("retry"),
            ),
            (
                "handover-build",
                "Retry: the base is fixed now.",
                Some("retry"),
            ),
            ("handover-build", "stop, this is not worth it", Some("stop")),
            (
                "handover-build",
                "revise-plan - the scope grew",
                Some("revise-plan"),
            ),
            ("handover-build", "revise-plan because the scope grew", None),
            ("handover-build", "retry it twice", None),
            ("handover-build", "retrying later", None),
            ("handover-build", "retry or stop?", None),
            ("handover-build", "please retry", None),
            ("not-run-build", "retry — the cache was stale", None),
        ];
        for (id, reply, want) in rows {
            let got = resolve(&question(id, &options), reply);
            match want {
                Some(option) => assert_eq!(
                    got.unwrap(),
                    Chosen {
                        text: option.into(),
                        reply: Some(reply.into())
                    },
                    "{reply}"
                ),
                None => assert!(got.is_err(), "{id} {reply}"),
            }
        }
    }

    #[test]
    fn a_number_picks_the_option_and_keeps_the_reply() {
        for reply in [
            "2", " 2. ", "2)", "(2)", "#2", "option 2", "Option 2", "D1 2", "d1: 2",
        ] {
            assert_eq!(
                chosen("D1", &["CSV", "TSV"], reply),
                Chosen {
                    text: "TSV".into(),
                    reply: Some(reply.into())
                },
                "{reply}"
            );
        }
    }

    #[test]
    fn a_list_answers_each_question_it_names() {
        let reply = "anyway: d1 2 , d2 1, d3 2";
        assert_eq!(chosen("D1", &["A", "B"], reply).text, "B");
        assert_eq!(chosen("D2", &["A", "B"], reply).text, "A");
        assert_eq!(chosen("D3", &["A", "B"], reply).text, "B");
        assert_eq!(chosen("D2", &["A", "B"], "D1 2; D2 1 and D3 2").text, "A");
        assert_eq!(chosen("D2", &["A", "B"], "D1=2\nD2 - 1").text, "A");
    }

    #[test]
    fn a_list_with_other_words_is_kept_as_written() {
        for reply in [
            "D1 2 unless it is slow",
            "D1 2, D2 maybe",
            "I like D1 2",
            "D12",
        ] {
            assert_eq!(
                chosen("D1", &["A", "B"], reply),
                Chosen {
                    text: reply.into(),
                    reply: None
                },
                "{reply}"
            );
        }
    }

    #[test]
    fn a_multiple_question_records_each_picked_option_in_order() {
        let options = ["CSV", "TSV", "Enable now, document the gap"];
        let multiple = Question {
            multiple: true,
            ..question("D1", &options)
        };
        let list = |labels: &[&str]| Some(labels.join("\n"));
        for (reply, expected) in [
            ("1, 3", list(&["CSV", "Enable now, document the gap"])),
            ("3 and 1", list(&["CSV", "Enable now, document the gap"])),
            ("tsv; csv", list(&["CSV", "TSV"])),
            (
                "CSV, Enable now, document the gap",
                list(&["CSV", "Enable now, document the gap"]),
            ),
            ("2", list(&["TSV"])),
            ("CSV\nTSV", list(&["CSV", "TSV"])),
            ("TSV\n1", list(&["CSV", "TSV"])),
            ("1, 1", list(&["CSV"])),
            // Not a list of options: the agent's words stand, as on any planner question.
            ("CSV and something else", None),
            ("1, 4", None),
        ] {
            let got = resolve(&multiple, reply).unwrap();
            match expected {
                Some(text) => {
                    let reply_kept = (text != reply).then(|| reply.to_string());
                    assert_eq!(
                        got,
                        Chosen {
                            text,
                            reply: reply_kept
                        },
                        "{reply}"
                    );
                }
                None => assert_eq!(got.text, reply, "{reply}"),
            }
        }
        // A single-answer question keeps a list as the owner's words.
        assert_eq!(chosen("D1", &options, "1, 3").text, "1, 3");
    }

    #[test]
    fn loose_words_answer_a_planner_question() {
        for reply in ["3a", "many rows, plus e/E keys", "let's do it!"] {
            assert_eq!(chosen("D3", &["One", "Many"], reply).text, reply);
        }
    }

    #[test]
    fn an_empty_reply_is_refused() {
        for reply in ["", "  ", "\n"] {
            assert_eq!(code("D1", &["A", "B"], reply), "not-an-answer", "{reply:?}");
        }
    }

    #[test]
    fn a_number_that_could_be_a_label_is_unclear() {
        assert_eq!(
            code("D1", &["2 retries", "3 retries"], "2"),
            "unclear-answer"
        );
        assert_eq!(code("D1", &["1", "2"], "D1 2"), "unclear-answer");
        // The label itself still works.
        assert_eq!(chosen("D1", &["1", "2"], "2").reply, None);
    }

    #[test]
    fn agreement_without_an_option_is_unclear_for_core_questions() {
        for reply in ["yes", "Yes.", "ok", "sounds good!", "no", "both"] {
            let error = resolve(&question("handover-plan", &["retry", "stop"]), reply).unwrap_err();
            assert_eq!(error.code, "unclear-answer", "{reply}");
            assert!(error.next.contains("1. retry, 2. stop"), "{}", error.next);
        }
        // An option named yes is still an option.
        assert_eq!(chosen("not-run-review", &["Yes", "No"], "yes").text, "yes");
    }

    #[test]
    fn core_questions_keep_their_typed_words() {
        assert_eq!(
            code("handover-plan", &["retry", "stop"], "2"),
            "not-an-answer"
        );
        assert_eq!(
            code("not-run-review", &["run", "stop"], "1"),
            "not-an-answer"
        );
        assert_eq!(
            code("approval-0123456789ab", &["approve", "change"], "1"),
            "not-an-answer"
        );
        assert_eq!(
            code("handover-plan", &["retry", "stop"], "retry it twice"),
            "not-an-answer"
        );
    }

    #[test]
    fn the_owner_words_are_kept_beside_the_answer() {
        for (name, id, text, reply, mismatch) in [
            (
                "handover conflict",
                "handover-build",
                "retry",
                "continue",
                true,
            ),
            ("handover same", "handover-build", "Retry", "retry", false),
            ("planner number", "D1", "retry", "2", true),
            ("planner agreeing", "D1", "retry", "yes", false),
            (
                "planner condition",
                "D1",
                "retry",
                "continue if needed",
                false,
            ),
        ] {
            let q = question(id, &["retry", "continue"]);
            let result = check_reply(&q, text, Some(reply));
            assert_eq!(result.is_err(), mismatch, "{name}: {result:?}");
            if let Err(refusal) = result {
                assert_eq!(refusal.code, "answer-mismatch", "{name}");
                assert!(
                    refusal.next.contains("retry") && refusal.next.contains("continue"),
                    "{name}"
                );
            }
        }
        let option = chosen("D3", &["One", "Many"], "Many");
        assert_eq!(
            owner_reply(&option, Some("many, plus e/E keys")).as_deref(),
            Some("many, plus e/E keys")
        );
        assert_eq!(owner_reply(&option, Some("Many")), None);
        assert_eq!(owner_reply(&option, Some("  ")), None);
        assert_eq!(owner_reply(&option, None), None);
        let numbered = chosen("D3", &["One", "Many"], "2");
        assert_eq!(owner_reply(&numbered, None).as_deref(), Some("2"));
        assert_eq!(owner_reply(&numbered, Some("3a")).as_deref(), Some("3a"));
    }
}
