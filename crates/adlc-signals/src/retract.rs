//! Planner retractions of signals that only the judgment added (contract §5, "Retracting a judgment signal").
use crate::{Signal, SignalId, SignalSet, Source};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The only signals a planner can retract, when a judgment of the request text alone added them.
/// A retracted `behavior-change` comes back from the diff when the build changes production code
/// (contract §5, "Retracting a judgment signal").
pub const RETRACTABLE: &[SignalId] = &[
    SignalId::UnclearRequest,
    SignalId::OutsideDependency,
    SignalId::BehaviorChange,
];

/// The longest retraction reason that the core keeps.
pub const REASON_LIMIT: usize = 300;

/// One applied retraction, as `signals.json` records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retraction {
    pub id: SignalId,
    /// The planner's reason, as the ticket holds it.
    pub reason: String,
    /// The reason that the judgment recorded when it added the signal.
    pub was: String,
}

/// Why the core refuses a retraction. The text names the next action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub message: String,
    pub next: String,
}

/// True when the signal came from the request judgment, not from a rule, a planner hint or the chain.
pub fn from_judgment(signal: &Signal) -> bool {
    let reason = signal.reason.as_str();
    signal.from == Source::Request
        && (reason.starts_with("judge ")
            || reason.starts_with("judge:")
            || reason.starts_with("harness judge:")
            || reason == crate::judge::GATED)
}

/// Removes each retracted signal from `signals` and returns the applied retractions.
///
/// `entries` is the ticket's `retractions` array. `raised` holds the signals that rules and planner
/// hints raise in the same refresh, and `chain` the signal ids of the checked statement chain. Each of
/// them keeps its signal. Every entry must be valid, or the core refuses and changes nothing.
/// An entry for a signal that `signals` no longer holds is valid only when `earlier` records it.
///
/// Only the `plan` step may retract. With `at_plan` false, each entry must repeat an `earlier`
/// retraction, with the same id and reason, and nothing changes.
pub fn retract(
    signals: &mut SignalSet,
    entries: &Value,
    raised: &[Signal],
    chain: &[String],
    earlier: &[Retraction],
    at_plan: bool,
) -> Result<Vec<Retraction>, Refused> {
    let refuse = |message: String| Refused {
        message,
        next: "Remove that entry from `retractions` in ticket.json, then call done again.".into(),
    };
    let Some(entries) = entries.as_array() else {
        return if entries.is_null() {
            Ok(vec![])
        } else {
            Err(refuse("`retractions` in ticket.json is not a list.".into()))
        };
    };
    let mut applied: Vec<Retraction> = Vec::new();
    let mut seen: Vec<SignalId> = Vec::new();
    for entry in entries {
        let id_text = entry.get("id").and_then(Value::as_str).unwrap_or("");
        let reason = entry
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>();
        let reason = reason.trim();
        let Some(id) = SignalId::parse(id_text).filter(|id| RETRACTABLE.contains(id)) else {
            return Err(refuse(format!(
                "The planner cannot retract `{id_text}`. Only `unclear-request`, `outside-dependency` and `behavior-change` can be retracted."
            )));
        };
        if reason.is_empty() || reason.chars().count() > REASON_LIMIT {
            return Err(refuse(format!(
                "The retraction of `{id_text}` needs a reason of 1 to {REASON_LIMIT} characters."
            )));
        }
        if seen.contains(&id) {
            return Err(refuse(format!(
                "`retractions` names `{id_text}` more than once."
            )));
        }
        seen.push(id);
        if !at_plan {
            if earlier.iter().any(|r| r.id == id && r.reason == reason) {
                continue;
            }
            return Err(refuse(format!(
                "Only the plan step can retract `{id_text}`. A retraction added or changed later has no effect."
            )));
        }
        let Some(current) = signals.iter().find(|s| s.id == id).cloned() else {
            if earlier.iter().any(|r| r.id == id) {
                continue;
            }
            return Err(refuse(format!(
                "The run has no `{id_text}` signal to retract."
            )));
        };
        if !from_judgment(&current) {
            return Err(refuse(format!(
                "`{id_text}` was raised by a rule ({}), not by the judgment. A rule-raised signal stays.",
                current.reason
            )));
        }
        if let Some(rule) = raised.iter().find(|s| s.id == id) {
            return Err(refuse(format!(
                "`{id_text}` is raised again in this step ({}). A rule-raised signal stays.",
                rule.reason
            )));
        }
        if chain.iter().any(|c| c == id.as_str()) {
            return Err(refuse(format!(
                "The checked statement chain holds `{id_text}`. A recorded signal stays."
            )));
        }
        applied.push(Retraction {
            id,
            reason: reason.into(),
            was: current.reason,
        });
    }
    for retraction in &applied {
        signals.remove(retraction.id);
    }
    Ok(applied)
}

/// Planner hints without the core's own echo: a ticket entry with the id and reason of a signal that
/// the run holds, or held before a retraction. Such an entry is not a new hint.
pub fn fresh_hints(entries: &Value, current: &SignalSet, retracted: &[Retraction]) -> Value {
    Value::Array(
        entries
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| {
                let id = entry.get("id").and_then(Value::as_str);
                let reason = entry.get("reason").and_then(Value::as_str);
                let echo = |signal: SignalId, text: &str| {
                    id == Some(signal.as_str()) && reason == Some(text)
                };
                !current.iter().any(|s| echo(s.id, &s.reason))
                    && !retracted.iter().any(|r| echo(r.id, &r.was))
            })
            .cloned()
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn set(signals: &[(SignalId, Source, &str)]) -> SignalSet {
        let mut set = SignalSet::default();
        set.merge(signals.iter().map(|(id, from, reason)| Signal {
            id: *id,
            from: *from,
            reason: (*reason).into(),
        }));
        set
    }

    fn judged() -> SignalSet {
        set(&[
            (
                SignalId::BehaviorChange,
                Source::Request,
                crate::judge::NOT_CONFIGURED,
            ),
            (
                SignalId::UnclearRequest,
                Source::Request,
                crate::judge::NOT_CONFIGURED,
            ),
            (
                SignalId::OutsideDependency,
                Source::Request,
                "judge: may call a service",
            ),
        ])
    }

    #[test]
    fn the_planner_retracts_judgment_signals_with_a_reason() {
        let mut signals = judged();
        let applied = retract(
            &mut signals,
            &json!([
                {"id": "unclear-request", "reason": "The issue has a Done-when list."},
                {"id": "outside-dependency", "reason": "Only local files are read."},
                {"id": "behavior-change", "reason": "Only docs change."}
            ]),
            &[],
            &[],
            &[],
            true,
        )
        .unwrap();
        assert_eq!(applied.len(), 3);
        assert_eq!(applied[0].was, crate::judge::NOT_CONFIGURED);
        assert!(signals.ids().is_empty());
    }

    #[test]
    fn rule_signals_stay() {
        for (signals, entry) in [
            (
                set(&[(
                    SignalId::BehaviorChange,
                    Source::Diff,
                    "src/app.ts changes code or executable data",
                )]),
                json!({"id": "behavior-change", "reason": "docs only"}),
            ),
            (
                set(&[(
                    SignalId::OutsideDependency,
                    Source::Request,
                    "The request names an outside dependency or one of its states.",
                )]),
                json!({"id": "outside-dependency", "reason": "no"}),
            ),
            (
                set(&[(
                    SignalId::UnclearRequest,
                    Source::Request,
                    "planner: judge: forged",
                )]),
                json!({"id": "unclear-request", "reason": "no"}),
            ),
            (
                set(&[(
                    SignalId::OwnerDecision,
                    Source::Request,
                    "The planner needs an owner decision",
                )]),
                json!({"id": "owner-decision", "reason": "no"}),
            ),
            (
                set(&[(
                    SignalId::OutsideDependency,
                    Source::Diff,
                    "judge: diff adds a fetch",
                )]),
                json!({"id": "outside-dependency", "reason": "no"}),
            ),
            (
                SignalSet::default(),
                json!({"id": "unclear-request", "reason": "no"}),
            ),
            (judged(), json!({"id": "unclear-request", "reason": " "})),
            (
                judged(),
                json!({"id": "unclear-request", "reason": "x".repeat(REASON_LIMIT + 1)}),
            ),
        ] {
            let mut after = signals.clone();
            let refused = retract(&mut after, &json!([entry]), &[], &[], &[], true);
            assert!(refused.is_err(), "{entry}");
            assert_eq!(after.ids(), signals.ids(), "{entry}");
        }
    }

    #[test]
    fn a_signal_raised_again_or_on_the_chain_stays() {
        let entry = json!([{"id": "unclear-request", "reason": "clear"}]);
        let rule = Signal {
            id: SignalId::UnclearRequest,
            from: Source::Request,
            reason: "The planner has low confidence".into(),
        };
        let mut signals = judged();
        assert!(retract(&mut signals, &entry, &[rule], &[], &[], true).is_err());
        assert!(signals.contains(SignalId::UnclearRequest));
        assert!(
            retract(
                &mut signals,
                &entry,
                &[],
                &["unclear-request".into()],
                &[],
                true
            )
            .is_err()
        );
        assert!(signals.contains(SignalId::UnclearRequest));
    }

    #[test]
    fn one_bad_entry_changes_nothing() {
        let mut signals = judged();
        let entries = json!([
            {"id": "outside-dependency", "reason": "local only"},
            {"id": "outside-dependency", "reason": "twice"}
        ]);
        assert!(retract(&mut signals, &entries, &[], &[], &[], true).is_err());
        assert_eq!(signals.ids(), judged().ids());
    }

    #[test]
    fn an_earlier_retraction_is_not_refused_again() {
        let mut signals = judged();
        let entries = json!([{"id": "outside-dependency", "reason": "local only"}]);
        let earlier = retract(&mut signals, &entries, &[], &[], &[], true).unwrap();
        assert!(
            retract(&mut signals, &entries, &[], &[], &earlier, true)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn only_the_plan_step_retracts() {
        let entries = json!([{"id": "outside-dependency", "reason": "local only"}]);
        let mut signals = judged();
        assert!(retract(&mut signals, &entries, &[], &[], &[], false).is_err());
        assert_eq!(signals.ids(), judged().ids());
        let earlier = retract(&mut signals, &entries, &[], &[], &[], true).unwrap();
        // A later step accepts the same entry, and refuses a changed or a new one.
        assert!(
            retract(&mut signals, &entries, &[], &[], &earlier, false)
                .unwrap()
                .is_empty()
        );
        let changed = json!([{"id": "outside-dependency", "reason": "changed"}]);
        assert!(retract(&mut signals, &changed, &[], &[], &earlier, false).is_err());
        let added = json!([
            {"id": "outside-dependency", "reason": "local only"},
            {"id": "unclear-request", "reason": "clear"}
        ]);
        assert!(retract(&mut signals, &added, &[], &[], &earlier, false).is_err());
        assert!(signals.contains(SignalId::UnclearRequest));
    }

    #[test]
    fn the_core_echo_is_not_a_fresh_hint() {
        let mut signals = judged();
        let ticket = json!(signals);
        assert_eq!(fresh_hints(&ticket, &signals, &[]), json!([]));
        let hint = json!([{"id": "unclear-request", "reason": "two readings"}]);
        assert_eq!(fresh_hints(&hint, &signals, &[]), hint);
        let retracted = retract(
            &mut signals,
            &json!([{"id": "unclear-request", "reason": "clear"}]),
            &[],
            &[],
            &[],
            true,
        )
        .unwrap();
        assert_eq!(fresh_hints(&ticket, &signals, &retracted), json!([]));
        assert_eq!(fresh_hints(&hint, &signals, &retracted), hint);
    }
}
