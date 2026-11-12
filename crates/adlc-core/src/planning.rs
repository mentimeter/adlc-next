//! The planning table and thin adapters to the ticket checks.

use crate::{
    state::Question,
    steps::{CheckCtx, Dispatch, Outcome, Step, StepTable},
};
use adlc_ticket::{
    plan::{self, Progress, Stage},
    program::Lookup,
};

const BRIEF: &str = "Plan run {run}. Read the full request verbatim in `{requestFile}`. The owner's request: {request}\nWrite .adlc/changes/{run}/ticket.json against adlc.ticket/1 and spec.md with Intent, Done when, Out of scope, optional Behavior, and Appendix in order. Give each Done-when line a Check N: `<command>` in Appendix. Write needed owner questions in questions.json as [{id, text, options}], using D1, D2 and so on. Preserve every answer exactly. Link each decision to a changed specSection or mark noChange true with specSection null. Call done when the files are ready.";

pub fn table() -> StepTable {
    StepTable::new(vec![
        Step { id: "plan", instruction: "Dispatch the planner. Write .adlc/changes/{run}/ticket.json and spec.md. Give every Done-when outcome a runnable check in Appendix, then call done.", may_write: &[".adlc/changes/{run}/**"], why: "Check the ticket and the spec before work starts.", check: check_plan, dispatch: Some(planner()) },
        Step { id: "questions", instruction: "Relay the core's questions. Submit each owner's answer word for word with answer. Dispatch the planner to link each answer to a changed specSection or noChange: true, then call done.", may_write: &[".adlc/changes/{run}/**"], why: "Owner decisions must be reflected in the plan or explicitly marked no change.", check: check_questions, dispatch: Some(planner()) },
        Step { id: "plan-approval", instruction: "Show the core's approval request. Submit the owner's approve or change answer. If the owner chooses change, ask what to change, dispatch the planner with that answer, then call done for a new approval request. After approval, call done.", may_write: &[".adlc/changes/{run}/**"], why: "The owner approves Done when, Out of scope and the decision answers, not unrelated prose.", check: check_approval, dispatch: Some(planner()) },
    ]).expect("planning steps have unique ids and short instructions")
}
fn planner() -> Dispatch {
    Dispatch {
        role: "planner",
        model: None,
        effort: None,
        brief: BRIEF,
    }
}
fn check_plan(ctx: &CheckCtx) -> Outcome {
    check(ctx, Stage::Plan)
}
fn check_questions(ctx: &CheckCtx) -> Outcome {
    check(ctx, Stage::Questions)
}
fn check_approval(ctx: &CheckCtx) -> Outcome {
    check(ctx, Stage::Approval)
}
fn check(ctx: &CheckCtx, stage: Stage) -> Outcome {
    let answers: Vec<_> = ctx
        .answers
        .iter()
        .map(|a| (a.question.as_str(), a.text.as_str()))
        .collect();
    match plan::check_step(
        ctx.top,
        ctx.run,
        ctx.state_dir,
        &answers,
        &Lookup::from_env(ctx.top),
        stage,
    ) {
        Ok(Progress::Pass) => Outcome::Pass,
        Ok(Progress::Ask(questions)) => Outcome::Ask {
            questions: questions
                .into_iter()
                .map(|q| Question {
                    id: q.id,
                    text: q.text,
                    options: q.options,
                })
                .collect(),
        },
        Err(problems) => Outcome::NotReady {
            message: problems
                .iter()
                .map(|p| {
                    format!(
                        "{}{}: {}",
                        p.file,
                        p.line.map_or(String::new(), |n| format!(":{n}")),
                        p.message
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
            next: problems
                .iter()
                .map(|p| p.next.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        },
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn core_ids_match_schema() {
        let mut value: serde_json::Value = serde_json::from_str(include_str!(
            "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        for _ in 0..100 {
            value["id"] = serde_json::json!(crate::ids::new_ticket_id());
            assert!(adlc_ticket::schema::ticket().validate(&value).is_empty());
        }
    }
}
