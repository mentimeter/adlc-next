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
