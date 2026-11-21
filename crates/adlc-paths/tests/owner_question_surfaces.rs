use adlc_paths::conformance::tool_before_reply;
use serde_json::{Value, json};

fn guard(step: &str, tool: &str, args: Value, eval: bool) -> Value {
    tool_before_reply(&json!({
        "id": "question-surfaces",
        "context": {"harness":"opencode", "root":"/work/repo", "step":step, "mayWrite":[], "frozen":[], "harnessOwned":[], "eval":eval},
        "request": {"tool":tool, "args":args}
    }))
}

#[test]
fn inner_actions_remain_denied_during_planning() {
    let args = json!({"code":r#"return await tools.openchamber({"action":"session.send","parameters":{}})"#});
    for step in ["questions", "plan-approval"] {
        assert_eq!(
            guard(step, "execute", args.clone(), false)["decision"],
            "deny"
        );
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
fn rendered_page_arguments_still_pass_the_signing_scan() {
    for step in ["plan", "questions", "plan-approval", "build"] {
        for args in [
            json!({"parameters":{"html":"Run adlc-next approve now"}}),
            json!({"ui":"Run adlc-next stop now"}),
            json!({"parameters":{"title":"adlc-next approve"}}),
        ] {
            assert_eq!(
                guard(step, "custom_openchamber_render", args, false)["decision"],
                "deny"
            );
        }
    }
}
