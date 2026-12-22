//! The plan diagram (contract §7.2, "Packet field: `planDiagram`").
//!
//! The planner subagent lists the parts, flows and changes of the planned change and returns
//! the list in its report. The agent that holds the run draws the diagram from the list, with
//! the shared diagram rules, and posts it in the chat after the approval request and before
//! the approval prompt. For a later approval request of the same run, the agent first asks
//! the owner whether to redraw it. `planReview.diagram` sets how often, with the levels of
//! `pullRequest.artifacts`. The core decides only the level. The planner decides, below
//! `every`, whether the change wants a diagram. The agent decides the form.
use crate::git::Repo;
use crate::settings::ArtifactsLevel;
use crate::state::{self, RunState};
use serde_json::{Value, json};

/// The diagram rules that every place which draws a diagram shares.
pub(crate) const RULES: &str = include_str!("diagram_rules.md");

/// The plan diagram level of `st`: the level that `start` set for the run, else the personal
/// `planReview.diagram`, else the run base's. A level that cannot be read is `off`.
pub(crate) fn level(repo: &Repo, st: &RunState) -> ArtifactsLevel {
    if st.eval {
        return ArtifactsLevel::Off;
    }
    let run = st.plan_diagram.as_deref().and_then(ArtifactsLevel::parse);
    let personal = crate::settings::Settings::load_for_run(st.eval)
        .ok()
        .and_then(|settings| settings.plan_review_diagram);
    if run.is_some() || personal.is_some() {
        return crate::settings::run_diagram(run, personal, false, None).unwrap_or_default();
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let base = serde_json::to_value(st)
        .ok()
        .and_then(|value| crate::pull_request_step::run_base_config(&repo.top, &dir, &value).ok())
        .flatten();
    crate::settings::run_diagram(None, None, false, base.as_ref()).unwrap_or_default()
}

/// Whether the owner already answered an approval request of this run, so a new approval
/// request asks before the diagram is drawn again.
pub(crate) fn repeat(st: &RunState) -> bool {
    st.answers
        .iter()
        .any(|answer| answer.question.starts_with("approval-"))
}

/// When the planner draws the diagram at `level`, or `None` at `off`.
fn when(level: ArtifactsLevel) -> Option<&'static str> {
    match level {
        ArtifactsLevel::Off => None,
        ArtifactsLevel::Complex => Some(
            "Draw it only when you rate the planned change complex: it adds, removes or rewires dependencies between several modules, or splits one decision across modules. Otherwise return no diagram.",
        ),
        ArtifactsLevel::Most => Some(
            "Draw it when you rate the planned change medium complexity or more: it touches more than one module or changes which module calls which. Otherwise return no diagram.",
        ),
        ArtifactsLevel::Every => Some("Draw it for every plan."),
    }
}

/// The diagram task for the planner at `level`, or `None` at `off`.
pub(crate) fn task(level: ArtifactsLevel) -> Option<String> {
    when(level).map(|when| {
        format!(
            "Plan diagram: list the parts, flows and changes of the planned change from spec.md and the code that it names, so that the agent that holds the run can draw the diagram. {when} Return a Markdown list under the heading `Plan diagram`, with these three headings in this order: `Parts` for the parts that the plan touches, in plain words; `Flows` for the calls or data flows between them that the plan adds, removes or keeps; `Changes` for what is added, changed or removed. Keep each item to one line. Do not draw the diagram. Do not restate the spec. Write no file: return the list at the end of your report, or the words `No plan diagram` with one line of reason."
        )
    })
}

/// The `planDiagram` packet field at plan approval, or `None` at `off`.
pub(crate) fn field(level: ArtifactsLevel, repeat: bool) -> Option<Value> {
    task(level).map(|task| {
        json!({
            "level": level.as_str(),
            "meter": level.meter(),
            "ask": repeat,
            "task": task,
            "rules": RULES.trim_end(),
        })
    })
}

/// The sentence for a step that dispatches the planner before plan approval, or `None` at
/// `off` or after the owner answered an approval request.
pub(crate) fn planner_instruction(level: ArtifactsLevel, repeat: bool) -> Option<String> {
    if repeat {
        return None;
    }
    task(level).map(|task| {
        format!(
            "When you dispatch the planner, add this task to the end of its brief, word for word: \"{task}\" Keep the latest plan diagram list that the planner returns for plan approval, and do not draw or show it yet."
        )
    })
}

/// The sentence for plan approval, or `None` at `off`.
pub(crate) fn approval_instruction(level: ArtifactsLevel, repeat: bool) -> Option<String> {
    const SHOW: &str = "Post the diagram in this chat after the approval request text and before you open any approval prompt, so the owner sees it while they decide. The diagram is not part of the plan and approves nothing. If the spec or the approval request is shown above it, end with one short line that tells the owner to scroll up to read it; otherwise add no such line.";
    task(level)?;
    Some(if repeat {
        format!(
            "The packet has planDiagram with ask: this is a later approval request of the run. After the approval request text and before you open any approval prompt, ask the owner one short question: whether to redraw the plan diagram for the changed plan, with the options Redraw and Keep, never Approve. On Redraw, dispatch the planner with planDiagram.task as its only task, draw the diagram from the list that it returns with planDiagram.rules, and post it. When the planner returns `No plan diagram`, post nothing about it and go on to the approval prompt. On Keep, draw nothing. {SHOW}"
        )
    } else {
        format!(
            "The packet has planDiagram: draw the plan diagram from the Parts, Flows and Changes list that the planner returned, with planDiagram.rules, and post it. If you have no list from this run's planner, dispatch the planner with planDiagram.task as its only task and draw from what it returns. When the planner returned `No plan diagram`, post nothing about it. {SHOW}"
        )
    })
}
