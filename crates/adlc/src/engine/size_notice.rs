//! Owner-facing notices for the size derived by the signal engine.

use crate::{refusal::Refusal, state::RunState};
use serde_json::{Value, json};
use std::path::Path;

fn canonical(size: &str) -> Option<&'static str> {
    match size {
        "small" | "minimal" | "quick" => Some("quick"),
        "bounded" | "light" => Some("light"),
        "standard" | "full" => Some("full"),
        "deep" => Some("deep"),
        _ => None,
    }
}

fn initial(size: &str) -> String {
    let note = match size {
        "quick" => {
            crate::owner_message::OwnerNote::new("This run is short: ADLC skips some checks.")
                .line("ADLC skips the risk check and the first test.")
                .line("Then it builds your change. Nothing is needed from you.")
        }
        "light" => {
            crate::owner_message::OwnerNote::new("This run is light: ADLC skips some checks.")
                .line("ADLC skips the risk check and the first test.")
                .line("Nothing is needed from you.")
        }
        "full" => crate::owner_message::OwnerNote::new("This run has a plan and more checks.")
            .line("ADLC plans your change before it checks it.")
            .line("Nothing is needed from you."),
        "deep" => crate::owner_message::OwnerNote::new("This run has a plan and deeper checks.")
            .line("ADLC plans your change and checks it more.")
            .line("Nothing is needed from you."),
        _ => unreachable!("only canonical sizes are queued"),
    };
    note.finish("size_notice.initial").render()
}

fn step_name(step: &str) -> Option<&'static str> {
    match step {
        "plan" => Some("a plan"),
        "questions" => Some("planning questions"),
        "plan-approval" => Some("plan approval"),
        "premortem" => Some("a premortem"),
        "test-first" => Some("a failing test first"),
        "base-proof" => Some("a base proof"),
        "build" => Some("a build step"),
        "static-checks" => Some("static checks"),
        "removal-check" => Some("a removal check"),
        "advisory-check" => Some("a dependency advisory check"),
        "mutation" => Some("mutation checks"),
        "review" => Some("review"),
        "second-opinion" => Some("a second opinion"),
        "measure" => Some("a measurement"),
        _ => None,
    }
}

/// The words of each review tag in a notice (contract §5, "Review findings that raise the level").
const TAG_WORDS: [(&str, &str); 3] = [
    ("sensitive", "a security or privacy change"),
    ("hard-to-undo", "a change that is hard to undo"),
    ("contract", "a change to a public contract"),
];

/// Push `ch` to `out`, with Markdown controls escaped and control characters left out.
fn push_escaped(out: &mut String, ch: char) {
    if matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>') {
        out.push('\\');
    }
    if !ch.is_control() {
        out.push(ch);
    }
}

/// One bounded, escaped sentence of review data on one line.
fn first_sentence(text: &str) -> Option<String> {
    let mut sentence = String::new();
    for word in text.split_whitespace() {
        if !sentence.is_empty() {
            sentence.push(' ');
        }
        for ch in word.chars() {
            if sentence.chars().count() >= 240 {
                break;
            }
            push_escaped(&mut sentence, ch);
        }
        if word.ends_with(['.', '!', '?']) || sentence.chars().count() >= 240 {
            break;
        }
    }
    if sentence.is_empty() {
        None
    } else {
        if !sentence.ends_with(['.', '!', '?']) {
            sentence.push('.');
        }
        Some(sentence)
    }
}

/// A review's finding is data. Show its id, its tag in words and one bounded sentence on one
/// line, without Markdown controls that could change the shape of the notice. A reason without
/// a tag, from an older core, shows only the sentence.
fn review_sentence(reason: &str) -> Option<String> {
    let (id, finding) = reason.strip_prefix("review: ")?.split_once(' ')?;
    let Some((words, rest)) = TAG_WORDS.iter().find_map(|(tag, words)| {
        finding
            .strip_prefix('(')?
            .strip_prefix(tag)?
            .strip_prefix(") ")
            .map(|rest| (*words, rest))
    }) else {
        return first_sentence(finding);
    };
    let mut name = String::new();
    for ch in id.chars().take(80) {
        push_escaped(&mut name, ch);
    }
    Some(match first_sentence(rest) {
        Some(sentence) => format!("Review confirmed {name} as {words}: {sentence}"),
        None => format!("Review confirmed {name} as {words}."),
    })
}

/// Summarize known signal ids. A review signal names one sentence from its finding.
fn why(signals: &adlc_signals::SignalSet, previous: &[String]) -> String {
    use adlc_signals::SignalId;
    if let Some(sentence) = signals.iter().find_map(|signal| {
        (signal.id == SignalId::SensitiveCode
            && !previous.iter().any(|id| id == signal.id.as_str()))
        .then(|| review_sentence(&signal.reason))
        .flatten()
    }) {
        return sentence;
    }
    let mut ids: Vec<_> = signals
        .iter()
        .filter(|signal| !previous.iter().any(|id| id == signal.id.as_str()))
        .map(|signal| signal.id)
        .collect();
    ids.sort_by_key(|id| id.as_str());
    ids.dedup();
    let labels: Vec<&str> = ids
        .into_iter()
        .take(3)
        .map(|id| match id {
            SignalId::BehaviorChange => "a behavior change",
            SignalId::SensitiveCode => "a sensitive code change",
            SignalId::TrustRootChange => "a trust root change",
            SignalId::InstructionChange => "an instruction change",
            SignalId::TeamRuleChange => "a team rule change",
            SignalId::OwnershipChange => "an ownership change",
            SignalId::UnclearRequest => "an unclear request",
            SignalId::OwnerDecision => "an owner decision",
            SignalId::Retroactive => "a retroactive change",
            SignalId::ExistingTestChange => "an existing test change",
            SignalId::OutsideDependency => "an outside dependency",
            SignalId::DependencyChange => "a dependency change",
            SignalId::WideChange => "a wide change",
            SignalId::WideChangeDeep => "a larger change",
            SignalId::LintIgnore => "a lint ignore",
            SignalId::TestLintIgnore => "a test lint ignore",
            SignalId::GatePolicyChange => "a gate policy change",
            SignalId::Removal => "a removal",
            SignalId::TestSetupChange => "a test setup change",
        })
        .collect();
    match labels.as_slice() {
        [] => "The run's signals and scope need more checks.".to_string(),
        [one] => format!("The run has {one}."),
        [one, two] => format!("The run has {one} and {two}."),
        [one, two, ..] => format!("The run has {one}, {two}, and other signals."),
    }
}

/// The order to post `sizeNotices`. It comes first in the instruction.
pub(crate) const RELAY: &str = "Post each notice in sizeNotices to the owner first, word for word, with its line breaks. Do not ask the owner to choose a size.";

/// Render one change with the facts captured when it occurred, not at relay time.
pub(crate) fn increase(old: &str, new: &str, adds: &str, why: &str, approved: bool) -> String {
    let approval = if approved {
        "Your approval carries over."
    } else {
        "A person approves the plan once."
    };
    let details = format!(
        "The run moved from {old} to {new}. {approval}\n  - **Adds:** {adds}\n  - **Why?:** {why}"
    );
    crate::owner_message::OwnerNote::new("This run now needs more checks.")
        .line("ADLC raised the level of checks for this run.")
        .line(approval)
        .detail(details)
        .finish("size_notice.increase")
        .render()
}

/// The notice for a level that a repository limit or ceiling keeps, such as
/// ``light (repo rule: `levels.limits.light.lines: 100`)``.
pub(crate) fn loosened_notice(label: &str, kind: adlc_signals::RuleKind) -> String {
    let why = if kind == adlc_signals::RuleKind::Ceiling {
        "The repository caps the level of these paths, and no gated signal fired"
    } else {
        "The repository set a looser level limit"
    };
    let details = format!(
        "This run is {label}. {why}, so the run does not need more checks. The gate reads the same rule."
    );
    let level = label
        .split_whitespace()
        .next()
        .unwrap_or("light")
        .trim_matches(|ch: char| !ch.is_ascii_alphanumeric());
    let line = if kind == adlc_signals::RuleKind::Ceiling {
        "A repository cap keeps the level low."
    } else {
        "A repository limit sets this level."
    };
    crate::owner_message::OwnerNote::new(format!("This run stays {level}."))
        .line(line)
        .line("The checks will not increase.")
        .detail(details)
        .finish("size_notice.loosened")
        .render()
}

/// Count only a passing person approval in the checked chain, not an answer, eval, or policy.
fn person_approved(top: &Path, st: &RunState) -> bool {
    if st.eval {
        return false;
    }
    let Ok(entries) = adlc_evidence::checked_chain(top, &st.run) else {
        return false;
    };
    let Ok(settings) = crate::signing::load_for_approval(top) else {
        return false;
    };
    let Ok(plan) = crate::planning::covered_plan(top, &st.run) else {
        return false;
    };
    let digest = plan.hash();
    let steps: Vec<String> = entries
        .iter()
        .map(|(_, bytes)| {
            serde_json::from_slice::<adlc_evidence::Statement>(bytes)
                .map(|statement| statement.predicate.step)
                .unwrap_or_default()
        })
        .collect();
    let moved = adlc_evidence::after_base_move(steps.iter().map(String::as_str));
    entries.iter().skip(moved).any(|(commit, bytes)| {
        let Ok(statement) = serde_json::from_slice::<adlc_evidence::Statement>(bytes) else {
            return false;
        };
        statement.predicate.step == "plan-approval"
            && !statement.predicate.eval
            && statement.predicate.result == adlc_evidence::StepResult::Pass
            && adlc_evidence::approval_evidence(&statement.predicate.evidence)
                .is_some_and(|evidence| evidence.plan == digest)
            && adlc_evidence::actor(top, commit).is_ok_and(|actor| actor == "person")
            && (matches!(settings.signer, adlc_evidence::Signer::Unsigned)
                || adlc_evidence::signed_or_fell_back(top, commit).unwrap_or(false))
    })
}

/// The raise notice for a size that `run` derives above the last observed size. None when the
/// size did not grow, or when no size was observed yet.
fn raise(top: &Path, run: &crate::signals::RunSignals, st: &RunState) -> Option<String> {
    let size = canonical(&run.derived.size)?;
    let old = st.observed_size.as_deref().and_then(canonical)?;
    if adlc_signals::steps::size_rank(size) <= adlc_signals::steps::size_rank(old) {
        return None;
    }
    let mut adds: Vec<String> = run
        .derived
        .steps
        .iter()
        .filter(|step| !st.observed_size_steps.contains(step))
        .filter_map(|step| step_name(step).map(str::to_string))
        .collect();
    adds.extend(
        run.derived
            .reviewers
            .iter()
            .filter(|reviewer| !st.observed_size_reviewers.contains(reviewer))
            .map(|reviewer| format!("{reviewer} review")),
    );
    let adds = if adds.is_empty() {
        "the checks for this level".to_string()
    } else {
        adds.join(", ")
    };
    // A repository floor that sets the new size names its rule (contract §5, "Level floors").
    let (label, why) = match run
        .level_rule
        .as_ref()
        .filter(|rule| rule.level == size && rule.kind == adlc_signals::RuleKind::Floor)
    {
        Some(rule) => (
            rule.label(),
            format!(
                "The repository sets at least {} for paths that match `{}`.",
                rule.level, rule.glob
            ),
        ),
        None => (
            size.to_owned(),
            why(&run.signals, &st.observed_size_signals),
        ),
    };
    Some(increase(old, &label, &adds, &why, person_approved(top, st)))
}

/// Every size raise of the run, for the plan approval text: the raises already observed and
/// one that the signals show but no packet observed yet. A raise that the agent did not post
/// still reaches the owner before the approval. Empty when the size never grew.
pub(crate) fn approval_notice(top: &Path, dir: &Path, st: &RunState) -> String {
    let unobserved = crate::signals::load(dir)
        .ok()
        .flatten()
        .and_then(|run| raise(top, &run, st));
    st.size_raises
        .iter()
        .chain(unobserved.as_ref())
        .map(|notice| format!("\n\n{notice}"))
        .collect()
}

/// Save every change, including those made by a subagent, until the main agent can relay it.
pub(crate) fn update(
    top: &Path,
    dir: &Path,
    st: &mut RunState,
    reply: &mut Value,
    relay: bool,
) -> Result<(), Refusal> {
    if let Some(run) = crate::signals::load(dir)?
        && let Some(size) = canonical(&run.derived.size)
    {
        let first = st.observed_size.as_deref().and_then(canonical).is_none();
        let raised = raise(top, &run, st);
        if let Some(notice) = raised {
            st.observed_size = Some(size.to_string());
            st.size_raises.push(notice.clone());
            st.pending_sizes.push(notice);
        } else if first {
            st.observed_size = Some(size.to_string());
            st.pending_sizes.push(initial(size).to_string());
        }
        // A repository limit that keeps the level shows once, when it starts to (contract §5,
        // "Level limits").
        let loosened = run
            .level_rule
            .as_ref()
            .filter(|rule| rule.kind != adlc_signals::RuleKind::Floor && rule.level == size);
        let label = loosened.map(adlc_signals::LevelRule::label);
        if let (Some(rule), Some(label)) = (loosened, &label)
            && st.observed_level_rule.as_ref() != Some(label)
        {
            st.pending_sizes.push(loosened_notice(label, rule.kind));
        }
        st.observed_level_rule = label;
        // Keep the last observed schedule, even when another signal did not raise the size.
        st.observed_size_steps = run.derived.steps;
        st.observed_size_reviewers = run.derived.reviewers;
        st.observed_size_signals = run.signals.ids();
    }
    if relay && !st.pending_sizes.is_empty() {
        // Before notices were saved in full, pendingSizes held just the size names.
        let mut legacy_previous = None;
        let approval = reply["step"].as_str() == Some("plan-approval");
        let lines: Vec<String> = st
            .pending_sizes
            .iter()
            .map(|notice| {
                if let Some(size) = canonical(notice) {
                    let line = if let Some(old) = legacy_previous {
                        increase(
                            old,
                            size,
                            "the checks for this level",
                            "The run's signals and scope need more checks.",
                            person_approved(top, st),
                        )
                    } else {
                        initial(size).to_string()
                    };
                    legacy_previous = Some(size);
                    line
                } else {
                    notice.clone()
                }
            })
            .filter(|notice| !approval || !st.size_raises.contains(notice))
            .collect();
        if !lines.is_empty() {
            reply["sizeNotices"] = json!(lines);
            // First, so that a question or the turn's last line cannot push the notice out.
            reply["instruction"] = json!(match reply["instruction"].as_str() {
                Some(rest) if !rest.is_empty() => format!("{RELAY} {rest}"),
                _ => RELAY.to_string(),
            });
        }
        st.pending_sizes.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_notice_fits_the_owner_note_shape() {
        for size in ["quick", "light", "full", "deep"] {
            let text = initial(size);
            assert!(
                crate::owner_message::validate_rendered(&text).is_empty(),
                "{size}: {text}"
            );
        }
        for approved in [false, true] {
            let text = increase("quick", "light", "a check", "A signal.", approved);
            assert!(
                crate::owner_message::validate_rendered(&text).is_empty(),
                "{approved}: {text}"
            );
        }
        for kind in [
            adlc_signals::RuleKind::Ceiling,
            adlc_signals::RuleKind::Limit,
        ] {
            let text = loosened_notice("light (repo rule: levels.limits.light.lines: 100)", kind);
            assert!(
                crate::owner_message::validate_rendered(&text).is_empty(),
                "{kind:?}: {text}"
            );
        }
    }
}
