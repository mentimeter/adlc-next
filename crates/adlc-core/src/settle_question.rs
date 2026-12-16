//! The settle question: at the second plan change after the run's first review, the core asks
//! the owner once whether to settle what is still undecided before the approval request
//! (contract 7.1, "The settle question").
use crate::state::{Answer, Question};
use adlc_evidence::{EvidenceRef, SETTLE_ANSWER_EVIDENCE, StepResult};

/// The id of the settle question.
pub const QUESTION: &str = "settle-first";
/// The answer that settles what is still undecided first.
pub const SETTLE: &str = "Settle first";
/// The answer that goes on to the approval request.
pub const GO_ON: &str = "Go on";

/// A statement of the run's chain that the settle rule reads. Other statements do not count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// A `review` statement, with any result.
    Review,
    /// A passing plan approval. `settled` is true when it records a settle answer.
    Approval { settled: bool },
    /// A `base-move` statement: the run waited for a newer base, an outside change.
    BaseMove,
}

/// Whether the open approval request is the second plan change after the run's first review,
/// and the settle question was not asked yet. `answered` says that run state holds an answer.
///
/// - Each passing plan approval after the first review is one plan change, except the first
///   approval after a base move. A move changes no plan.
/// - The open request is itself a plan change, unless it follows a base move.
pub fn due(chain: &[Entry], answered: bool) -> bool {
    if answered
        || chain
            .iter()
            .any(|entry| matches!(entry, Entry::Approval { settled: true }))
    {
        return false;
    }
    let Some(first_review) = chain.iter().position(|entry| *entry == Entry::Review) else {
        return false;
    };
    let mut changes = 0;
    let mut after_move = false;
    for entry in &chain[first_review + 1..] {
        match entry {
            Entry::BaseMove => after_move = true,
            Entry::Approval { .. } if after_move => after_move = false,
            Entry::Approval { .. } => changes += 1,
            Entry::Review => {}
        }
    }
    !after_move && changes >= 1
}

/// The evidence value of an answer: `settle-first` or `go-on`.
pub fn evidence_value(answer: &str) -> &'static str {
    if answer.trim().eq_ignore_ascii_case(SETTLE) {
        adlc_evidence::SETTLE_ANSWERS[0]
    } else {
        adlc_evidence::SETTLE_ANSWERS[1]
    }
}

/// The owner's answer that the next approval records: the latest answer, while no approval in
/// the chain records one yet.
pub fn pending_answer<'a>(chain: &[Entry], answers: &'a [Answer]) -> Option<&'a Answer> {
    if chain
        .iter()
        .any(|entry| matches!(entry, Entry::Approval { settled: true }))
    {
        return None;
    }
    answers.iter().rfind(|answer| answer.question == QUESTION)
}

/// The run's chain as the settle rule reads it. An unreadable chain gives no entries, so
/// the question does not show.
pub(crate) fn chain(top: &std::path::Path, run: &str, eval: bool) -> Vec<Entry> {
    let Ok(entries) = adlc_evidence::read_chain(top, run) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(bytes).ok())
        .filter(|st| st.predicate.eval == eval)
        .filter_map(|st| match st.predicate.step.as_str() {
            "review" => Some(Entry::Review),
            adlc_evidence::BASE_MOVE_STEP => Some(Entry::BaseMove),
            "plan-approval" if st.predicate.result == StepResult::Pass => {
                adlc_evidence::approval_evidence(&st.predicate.evidence).map(|evidence| {
                    Entry::Approval {
                        settled: evidence.settle.is_some(),
                    }
                })
            }
            _ => None,
        })
        .collect()
}

/// The question, when it is due for this run. Eval runs never see it: their policy has no
/// answer for it.
pub(crate) fn question(
    top: &std::path::Path,
    run: &str,
    eval: bool,
    answers: &[Answer],
) -> Option<Question> {
    if eval {
        return None;
    }
    let answered = answers.iter().any(|answer| answer.question == QUESTION);
    due(&chain(top, run, eval), answered).then(|| Question {
        id: QUESTION.into(),
        text: "The plan changed again after review. Each change needs a new approval, new code and another review round. Settle what is still undecided first, or go on to the approval request?".into(),
        options: vec![SETTLE.into(), GO_ON.into()],
        recommended: Some(SETTLE.into()),
        reason: Some("One change that settles every open point costs one more review round, not one for each point.".into()),
        ..Default::default()
    })
}

/// The evidence entry that the next plan approval records, if any.
pub(crate) fn evidence(
    top: &std::path::Path,
    run: &str,
    eval: bool,
    answers: &[Answer],
) -> Option<EvidenceRef> {
    if eval {
        return None;
    }
    pending_answer(&chain(top, run, eval), answers).map(|answer| EvidenceRef {
        name: SETTLE_ANSWER_EVIDENCE.into(),
        digest: evidence_value(&answer.text).into(),
    })
}

/// The notice on the approval request after the owner chose to settle first.
pub(crate) fn notice(top: &std::path::Path, run: &str, answers: &[Answer]) -> String {
    match pending_answer(&chain(top, run, false), answers) {
        Some(answer) if evidence_value(&answer.text) == adlc_evidence::SETTLE_ANSWERS[0] => {
            "\n\n#### Settle first\nYou chose to settle what is still undecided first. Choose change and name every open point in that one change.".into()
        }
        _ => String::new(),
    }
}
