use crate::{SignalId, SignalSet};
use serde::{Deserialize, Serialize};
pub const ORDER: &[&str] = &[
    "plan",
    "questions",
    "plan-approval",
    "premortem",
    "test-first",
    "build",
    "static-checks",
    "mutation",
    "review",
    "second-opinion",
];

/// Canonical checks may run again when an earlier requirement is introduced.
pub fn repeatable(step: &str) -> bool {
    ORDER.contains(&step)
}

/// Keep history stable and rebuild pending checks in the derived order.
pub fn reschedule(recorded: &[String], open: usize, derived: &[String]) -> Vec<String> {
    let boundary = open.saturating_add(1).min(recorded.len());
    let completed = &recorded[..boundary];
    let queued = &recorded[boundary..];
    let mut steps = completed.to_vec();
    if let Some(first_pending) = derived
        .iter()
        .position(|step| !completed.contains(step) || queued.contains(step))
    {
        steps.extend(
            derived[first_pending..]
                .iter()
                .filter(|step| {
                    !completed.contains(step) || queued.contains(step) || repeatable(step)
                })
                .cloned(),
        );
    }
    steps
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotRun {
    pub step: String,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSteps {
    pub steps: Vec<String>,
    pub not_run: Vec<NotRun>,
    pub reviewers: Vec<String>,
    pub size: String,
}
pub fn added_by(id: SignalId) -> &'static [&'static str] {
    match id {
        SignalId::BehaviorChange => &["test-first", "mutation", "review"],
        SignalId::SensitiveCode => &["premortem", "plan-approval", "review", "second-opinion"],
        SignalId::TrustRootChange => &["plan-approval", "second-opinion"],
        SignalId::UnclearRequest => &["questions", "plan-approval"],
    }
}
/// Explains recorded requirements without replacing the run's decisions with current defaults.
pub fn explain(
    id: SignalId,
    present: bool,
    recorded: &[String],
    not_run: &[NotRun],
    available: &[&str],
) -> Vec<serde_json::Value> {
    ORDER
        .iter()
        .filter(|step| {
            ["plan", "build"].contains(step)
                || added_by(id).contains(step)
                || (**step == "static-checks"
                    && (available.contains(step) || recorded.iter().any(|s| s == *step)))
        })
        .filter_map(|step| {
            if !present {
                return Some(serde_json::json!({"step":step,"state":"would-add"}));
            }
            if let Some(n) = not_run.iter().find(|n| n.step == *step) {
                return Some(serde_json::json!({"step":step,"state":"not-run","reason":n.reason}));
            }
            recorded
                .iter()
                .any(|s| s == *step)
                .then(|| serde_json::json!({"step":step,"state":"in-run"}))
        })
        .collect()
}
pub fn derive(signals: &SignalSet, available: &[&str]) -> RunSteps {
    let mut wanted = vec![];
    let mut reviewers = vec![];
    for s in signals.iter() {
        wanted.extend_from_slice(added_by(s.id));
        match s.id {
            SignalId::BehaviorChange => reviewers.extend(["correctness".into(), "tests".into()]),
            SignalId::SensitiveCode => reviewers.push("security".into()),
            _ => {}
        }
    }
    let mut out = RunSteps {
        steps: vec![],
        not_run: vec![],
        reviewers,
        size: if signals.contains(SignalId::SensitiveCode)
            || signals.contains(SignalId::TrustRootChange)
        {
            "deep"
        } else if wanted.is_empty() {
            "small"
        } else {
            "standard"
        }
        .into(),
    };
    if wanted.is_empty() {
        out.steps.push("minimal".into());
        if available.contains(&"static-checks") {
            out.steps.push("static-checks".into());
        }
        return out;
    }
    wanted.extend(["plan", "build"]);
    if available.contains(&"static-checks") {
        wanted.push("static-checks");
    }
    for step in ORDER {
        if wanted.contains(step) {
            if available.contains(step) {
                out.steps.push((*step).into());
            } else {
                out.not_run.push(NotRun {
                    step: (*step).into(),
                    reason: format!("{step} is not built in this version of adlc-next"),
                });
            }
        }
    }
    out
}
