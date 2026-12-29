//! The route of a plan need inside a feedback round (contract §6, "Plan revision in a
//! feedback round"). One function picks the route from records only; the owner signs each
//! revised plan.
//!
//! The route table is checked in order. The first row that matches wins:
//!
//! 1. The builder changed the plan files: `restore`.
//! 2. A picked item names a changed test-first test or a path that raised a signal, or is
//!    marked as a design change: `revise`.
//! 3. The report names a picked item and the judge answers `owner-needed`: `revise`.
//! 4. The judge answers `agent-fix`, or the report names no picked item: `retry`.
//! 5. A failed Appendix check: `retry`.
//! 6. The report names a picked item and there is no usable verdict: `ask`.
//!
//! A bound maps the round's spent automatic tries and revisions and the run's limits to
//! `ask` or the fallback `revise`, never to an end.

use crate::round_scope::PlanNeed;
use adlc_paths::config::RoundLimits;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The run-log event of each route decision.
pub(crate) const LOG_EVENT: &str = "plan-route";
/// The source of an automatic route.
pub(crate) const SOURCE: &str = "core";
/// The option of an automatic revision that restores the plan files.
pub(crate) const KEEP_PLAN: &str = "Keep the plan";

/// The route of a plan need in a feedback round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Route {
    /// The builder edits the plan files back.
    Restore,
    /// The builder fixes the need inside the approved plan.
    Retry,
    /// ADLC runs the planner and queues a plan approval.
    Revise,
    /// ADLC asks the owner today's question.
    Ask,
}

impl Route {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Restore => "restore",
            Self::Retry => "retry",
            Self::Revise => "revise",
            Self::Ask => "ask",
        }
    }
}

/// The route and the row that decided it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Decision {
    pub route: Route,
    pub row: String,
}

impl Decision {
    fn new(route: Route, row: &str) -> Self {
        Self {
            route,
            row: row.to_owned(),
        }
    }
}

/// The facts that the route reads.
#[derive(Debug, Clone)]
pub(crate) struct Facts<'a> {
    /// The open needs of the round.
    pub needs: &'a [PlanNeed],
    /// The picked items of the round, as the round record holds them.
    pub picked: &'a [Value],
    /// The picked item id that the builder's report names, when one does.
    pub report_item: Option<&'a str>,
    /// The judge's verdict for the report, when a judge gave a usable one.
    pub verdict: Option<&'a str>,
    /// How many automatic retry rounds the round spent.
    pub retries: u32,
    /// How many automatic revisions the round spent.
    pub revisions: u32,
    /// Whether the same `done` repeated on an unchanged checkout.
    pub repeated: bool,
}

/// Whether a picked item names `path` of a changed test-first test or a signal.
fn item_names(item: &Value, path: &str) -> bool {
    if item["path"].as_str() == Some(path) {
        return true;
    }
    item["text"]
        .as_str()
        .is_some_and(|text| text.contains(path))
}

/// Whether a picked item is marked as a design change.
fn item_is_design_change(item: &Value) -> bool {
    item["designChange"] == true
}

/// Whether a picked item matches a path of a need.
fn picked_matches(needs: &[PlanNeed], picked: &[Value]) -> bool {
    if picked.iter().any(item_is_design_change) {
        return true;
    }
    needs.iter().any(|need| match need {
        PlanNeed::TestFirstChanged(path) => picked.iter().any(|item| item_names(item, path)),
        PlanNeed::Signal(id) => picked.iter().any(|item| {
            item_names(item, id) || item["text"].as_str().is_some_and(|t| t.contains(id))
        }),
        _ => false,
    })
}

/// Whether the needs include one that a picked item or a report can settle: a changed
/// test-first test or a signal that needs plan approval.
fn has_plan_change_need(needs: &[PlanNeed]) -> bool {
    needs
        .iter()
        .any(|need| matches!(need, PlanNeed::TestFirstChanged(_) | PlanNeed::Signal(_)))
}

/// The route for `facts`, with the first matching row of the route table.
pub(crate) fn route(facts: &Facts<'_>) -> Decision {
    if facts
        .needs
        .iter()
        .any(|need| matches!(need, PlanNeed::PlanEdited))
    {
        return Decision::new(Route::Restore, "restore-edited-plan");
    }
    if has_plan_change_need(facts.needs) {
        if picked_matches(facts.needs, facts.picked) {
            return after_revision_bound(facts, Route::Revise, "picked-item-names-need");
        }
        if let Some(item) = facts.report_item {
            if facts.verdict == Some("owner-needed") {
                return after_revision_bound(facts, Route::Revise, "judge-owner-needed");
            }
            if facts.verdict == Some("agent-fix") {
                return retry_or_revise(facts, "judge-agent-fix");
            }
            // A report names a picked item, and no judge is available or the judge gave no
            // usable verdict: ask the owner today's question.
            return Decision::new(
                Route::Ask,
                if item.is_empty() {
                    "no-usable-verdict"
                } else {
                    "no-usable-verdict"
                },
            );
        }
        // The report names no picked item of the round.
        return retry_or_revise(facts, "report-names-no-item");
    }
    if !facts.needs.is_empty()
        && facts
            .needs
            .iter()
            .all(|need| matches!(need, PlanNeed::AppendixFailed))
    {
        return retry_or_revise(facts, "appendix-check-failed");
    }
    retry_or_revise(facts, "fallback")
}

/// After a revision is spent, a new need asks the owner. Otherwise the route holds.
fn after_revision_bound(facts: &Facts<'_>, route: Route, row: &str) -> Decision {
    if facts.revisions >= 1 {
        return Decision::new(Route::Ask, "bounds-revision-spent");
    }
    Decision::new(route, row)
}

/// `retry` falls back to `revise` once when the automatic round ended or the `done`
/// repeated on an unchanged checkout. A second revision asks the owner.
fn retry_or_revise(facts: &Facts<'_>, row: &str) -> Decision {
    if facts.revisions >= 1 {
        return Decision::new(Route::Ask, "bounds-revision-spent");
    }
    if facts.retries >= 1 {
        return Decision::new(Route::Revise, "auto-round-fallback");
    }
    if facts.repeated {
        return Decision::new(Route::Revise, "repeat-fallback");
    }
    Decision::new(Route::Retry, row)
}

/// The run's cost so far, as the bound needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cost {
    pub value: f64,
    pub complete: bool,
}

/// The round's counts and the run's limits for a bound.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bound {
    pub retries: u32,
    pub revisions: u32,
    pub cause_rounds: u32,
    pub run_rounds: u32,
    pub limits: RoundLimits,
    pub cost: Option<Cost>,
}

/// The bound for the round. Returns `Some` when a bound decides the route: a reached
/// run round limit or cost limit asks the owner, one spent automatic round starts the
/// revision, and a spent revision asks the owner. Never returns an end.
pub(crate) fn bound(input: &Bound) -> Option<Decision> {
    if let (Some(max), Some(cost)) = (input.limits.max_cost_usd, input.cost)
        && cost.complete
        && cost.value >= max
    {
        return Some(Decision::new(Route::Ask, "bounds-cost-limit"));
    }
    if input.run_rounds >= input.limits.per_run {
        return Some(Decision::new(Route::Ask, "bounds-run-rounds"));
    }
    if input.cause_rounds >= input.limits.per_cause {
        return Some(Decision::new(Route::Ask, "bounds-cause-rounds"));
    }
    if input.revisions >= 1 {
        return Some(Decision::new(Route::Ask, "bounds-revision-spent"));
    }
    if input.retries >= 1 {
        return Some(Decision::new(Route::Revise, "auto-round-fallback"));
    }
    None
}

/// The picked item id that `report` names, when it names one of `picked`.
pub(crate) fn named_item<'a>(report: &str, picked: &'a [Value]) -> Option<&'a str> {
    picked.iter().find_map(|item| {
        let id = item["id"].as_str()?;
        (!id.is_empty() && report.contains(id)).then_some(id)
    })
}

#[cfg(test)]
mod tests;
