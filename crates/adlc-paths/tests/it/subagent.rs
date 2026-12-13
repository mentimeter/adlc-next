use adlc_paths::decide::{Decision, StepContext, decide};
use adlc_paths::tools::{Access, classify, known_tool};
use serde_json::{Value, json};

fn calls() -> [Value; 2] {
    [
        json!({
            "agent": "general",
            "description": "Plan a text export",
            "prompt": "Act as planner for run T-example. Read .git/adlc-next/runs/T-example/request.txt and update the plan.",
            "model": "example/planner"
        }),
        json!({
            "agent": "general",
            "description": "Update the export plan",
            "sessionID": "synthetic-planner-session",
            "prompt": "Reflect the owner's answer in the plan for run T-example."
        }),
    ]
}

fn context(step: &str) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: step.into(),
        may_write: vec![".adlc/changes/T-example/**".into()],
        protected: vec!["tests/export.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    }
}

#[test]
fn subagent_is_allowed_at_questions_and_plan_approval() {
    for step in ["questions", "plan-approval"] {
        for tool in ["subagent", "Subagent", "SUBAGENT"] {
            for args in calls() {
                assert_eq!(
                    decide(&context(step), tool, &args),
                    Decision::Allow,
                    "{step}: {tool}: {args}"
                );
            }
        }
    }
}

#[test]
fn subagent_matches_task_at_every_step() {
    // All built-in step names, plus a custom step for the guard's fallback.
    for step in [
        "minimal",
        "plan",
        "questions",
        "plan-approval",
        "test-first",
        "base-proof",
        "build",
        "static-checks",
        "mutation",
        "review",
        "second-opinion",
        "pull-request",
        "custom",
    ] {
        for tool in ["subagent", "Subagent", "SUBAGENT"] {
            for args in calls() {
                assert_eq!(
                    classify("opencode", tool, &args),
                    classify("opencode", "task", &args),
                    "{step}: {tool}: {args}"
                );
                assert_eq!(
                    decide(&context(step), tool, &args),
                    decide(&context(step), "task", &args),
                    "{step}: {tool}: {args}"
                );
            }
        }
    }
}

#[test]
fn subagent_is_a_known_read_tool_not_an_argument_name_guess() {
    for tool in ["subagent", "Subagent", "SUBAGENT"] {
        assert!(known_tool(tool), "{tool}");
        let args = json!({"filePath": "tests/export.rs", "path": "/outside/notes"});
        assert_eq!(classify("opencode", tool, &args), Access::Read, "{tool}");
        assert_eq!(
            classify("opencode", tool, &args),
            classify("opencode", "task", &args),
            "{tool}"
        );
    }
}
