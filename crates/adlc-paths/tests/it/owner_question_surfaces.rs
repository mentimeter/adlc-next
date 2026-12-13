use adlc_paths::conformance::tool_before_reply;
use serde_json::{Value, json};

fn guard(step: &str, tool: &str, args: Value, eval: bool) -> Value {
    tool_before_reply(&json!({
        "id": "question-surfaces",
        "context": {"harness":"opencode", "root":"/work/repo", "step":step, "mayWrite":[], "protected":[], "harnessOwned":[], "eval":eval},
        "request": {"tool":tool, "args":args}
    }))
}

#[test]
fn session_actions_pass_in_every_step() {
    for action in ["session.send", "session.create", "pr.watch"] {
        let code = format!(
            r#"return await tools.openchamber({{"action":"{action}","parameters":{{"title":"x"}}}})"#
        );
        for step in ["plan", "questions", "plan-approval", "build", "review"] {
            for (tool, args) in [
                ("execute", json!({"code": code})),
                (
                    "openchamber",
                    json!({"action": action, "parameters": {"title": "x"}}),
                ),
            ] {
                assert_eq!(
                    guard(step, tool, args, false)["decision"],
                    "allow",
                    "{step} {tool} {action}"
                );
            }
        }
    }
}

#[test]
fn eval_cannot_ask_on_a_rendered_page() {
    for args in [
        json!({"parameters":{"awaitAnswer":true}}),
        json!({"answerLater":true}),
        json!({"parameters":{"share":{"recipients":["reader"]}}}),
    ] {
        for step in ["plan", "questions", "plan-approval", "build"] {
            assert_eq!(
                guard(step, "openchamber_render", args.clone(), true)["decision"],
                "deny"
            );
            assert_eq!(
                guard(step, "openchamber_render", args.clone(), false)["decision"],
                "allow"
            );
        }
    }
}

#[test]
fn rendered_pages_pass_whatever_text_they_hold() {
    for step in ["plan", "questions", "plan-approval", "build"] {
        for args in [
            json!({"parameters":{"html":"Run adlc-next approve now"}}),
            json!({"ui":"Run adlc-next stop now"}),
            json!({"parameters":{"title":"adlc-next approve"}}),
        ] {
            assert_eq!(
                guard(step, "custom_openchamber_render", args, false)["decision"],
                "allow"
            );
        }
    }
}
