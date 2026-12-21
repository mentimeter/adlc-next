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

fn initial(size: &str) -> &'static str {
    match size {
        "quick" => "🚦 **This run is quick:** no plan or build step.",
        "light" => "🚦 **This run is light:** no premortem and no failing test first.",
        "full" => "🚦 **This run is full:** a plan and more checks.",
        "deep" => "🚦 **This run is deep:** a plan and deeper checks.",
        _ => unreachable!("only canonical sizes are queued"),
    }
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
        _ => None,
    }
}

/// A review's finding is data. Show one bounded sentence on one line, without Markdown
/// controls that could change the shape of the notice.
fn review_sentence(reason: &str) -> Option<String> {
    let (_, finding) = reason.strip_prefix("review: ")?.split_once(' ')?;
    let mut sentence = String::new();
    for word in finding.split_whitespace() {
        if !sentence.is_empty() {
            sentence.push(' ');
        }
        for ch in word.chars() {
            if sentence.chars().count() >= 240 {
                break;
            }
            if matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>') {
                sentence.push('\\');
            }
            if !ch.is_control() {
                sentence.push(ch);
            }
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

/// Render one change with the facts captured when it occurred, not at relay time.
pub(crate) fn increase(old: &str, new: &str, adds: &str, why: &str, approved: bool) -> String {
    let approval = if approved {
        "Your approval carries over."
    } else {
        "A person approves the plan once."
    };
    format!(
        "⬆️ **This run now needs more checks: {old} → {new}.** {approval}\n  - **Adds:** {adds}\n  - **Why?:** {why}"
    )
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
        let previous = st.observed_size.as_deref().and_then(canonical);
        let raised = previous.is_some_and(|old| {
            adlc_signals::steps::size_rank(size) > adlc_signals::steps::size_rank(old)
        });
        if previous.is_none() || raised {
            let notice = if let Some(old) = previous {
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
                let why = why(&run.signals, &st.observed_size_signals);
                increase(old, size, &adds, &why, person_approved(top, st))
            } else {
                initial(size).to_string()
            };
            st.observed_size = Some(size.to_string());
            st.pending_sizes.push(notice);
        }
        // Keep the last observed schedule, even when another signal did not raise the size.
        st.observed_size_steps = run.derived.steps;
        st.observed_size_reviewers = run.derived.reviewers;
        st.observed_size_signals = run.signals.ids();
    }
    if relay && !st.pending_sizes.is_empty() {
        // Before notices were saved in full, pendingSizes held just the size names.
        let mut legacy_previous = None;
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
            .collect();
        reply["sizeNotices"] = json!(lines);
        let first = "Post each notice in sizeNotices to the owner, word for word, with its line breaks. Do not ask the owner to choose a size.";
        reply["instruction"] = json!(match reply["instruction"].as_str() {
            Some(rest) if !rest.is_empty() => format!("{rest} {first}"),
            _ => first.to_string(),
        });
        st.pending_sizes.clear();
    }
    Ok(())
}
