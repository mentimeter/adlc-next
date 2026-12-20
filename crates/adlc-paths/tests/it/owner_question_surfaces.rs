use adlc_paths::conformance::tool_before_reply;
use serde_json::{Value, json};

fn guard(step: &str, tool: &str, args: Value, eval: bool) -> Value {
    tool_before_reply(&json!({
        "id": "question-surfaces",
        "context": {"harness":"opencode", "root":"/work/repo", "step":step, "mayWrite":[], "protected":[], "harnessOwned":[], "eval":eval, "session":"root", "runSessions":["root", "child"]},
        "request": {"tool":tool, "args":args}
    }))
}

#[test]
fn session_actions_pass_in_every_step() {
    for (args, expected) in [
        (
            json!({"action":"session.send", "parameters":{"sessionId":"child", "prompt":"x"}}),
            "allow",
        ),
        (
            json!({"action":"session.send", "parameters":{"sessionId":"unrelated", "prompt":"x"}}),
            "deny",
        ),
        (
            json!({"action":"session.send", "parameters":{"sessionId":"child", "projectId":"other", "prompt":"x"}}),
            "deny",
        ),
        (
            json!({"action":"session.create", "parameters":{"ownWork":true, "title":"x"}}),
            "allow",
        ),
        (
            json!({"action":"session.create", "parameters":{"projectId":"other", "title":"x"}}),
            "deny",
        ),
        (
            json!({"action":"session.link", "parameters":{"sessionId":"root", "link":{"url":"https://example.test", "title":"x", "kind":"issue"}}}),
            "allow",
        ),
        (
            json!({"action":"session.link", "parameters":{"sessionId":"unrelated"}}),
            "deny",
        ),
        (
            json!({"action":"session.fork", "parameters":{"sessionId":"child"}}),
            "allow",
        ),
        (
            json!({"action":"session.fork", "parameters":{"sessionId":"unrelated"}}),
            "deny",
        ),
        (
            json!({"action":"session.create", "parameters":{"ownWork":true, "directory":"/other"}}),
            "deny",
        ),
        (
            json!({"action":"session.list", "parameters":{"query":"x"}}),
            "allow",
        ),
        (
            json!({"action":"wait.start", "parameters":{"source":"timer", "args":{"minutes":1}}}),
            "allow",
        ),
        (
            json!({"action":"wait.start", "parameters":{"directory":"/work/repo", "source":"timer", "args":{"minutes":1}}}),
            "allow",
        ),
        (
            json!({"action":"wait.start", "parameters":{"directory":"/other", "source":"timer", "args":{"minutes":1}}}),
            "deny",
        ),
        (
            json!({"action":"lead.decisions", "parameters":{"directory":"/work/repo"}}),
            "allow",
        ),
        (
            json!({"action":"wait.start", "parameters":{"source":"script", "args":{"code":"return {}", "minutes":1}}}),
            "deny",
        ),
        (json!({"action":"lead.decisions"}), "allow"),
        (json!({"action":"lead.digest"}), "allow"),
        (
            json!({"action":"lead.digest", "parameters":{"news":["x"]}}),
            "deny",
        ),
        (
            json!({"action":"pool.knowledge", "parameters":{"poolId":"pool", "pool":{"query":"x"}}}),
            "allow",
        ),
        (
            json!({"action":"pool.knowledge", "parameters":{"poolId":"pool", "pool":{"knowledge":["x"]}}}),
            "deny",
        ),
    ] {
        let code = format!("return await tools.openchamber({args})");
        for step in [
            "plan",
            "questions",
            "plan-approval",
            "build",
            "mutation",
            "review",
        ] {
            for (tool, args) in [
                ("execute", json!({"code": code})),
                ("openchamber", args.clone()),
                ("client_openchamber", args.clone()),
            ] {
                assert_eq!(
                    guard(step, tool, args, false)["decision"],
                    expected,
                    "{step} {tool} {code}"
                );
            }
        }
    }
    for (code, expected) in [
        (
            r#"return await tools.openchamber({action:'session.send', parameters:{sessionId:'child', prompt:'x'}})"#,
            "allow",
        ),
        (
            r#"await tools.openchamber({action:'session.list'}); await tools.openchamber({action:'session.send', parameters:{sessionId:'unrelated', prompt:'x'}})"#,
            "deny",
        ),
        (
            r#"return tools.openchamber({action:'session.send', action:'session.list'})"#,
            "deny",
        ),
        (
            r#"return tools.openchamber({action:'session.send', parameters:{sessionId:target}})"#,
            "deny",
        ),
        (r#"return 'tools.openchamber is a tool'"#, "allow"),
        (
            r#"const openchamber = await search('openchamber'); return openchamber"#,
            "allow",
        ),
        (r#"return `openchamber ${value}`"#, "allow"),
        (r#"return `${value} openchamber`"#, "allow"),
        (
            r#"if (true) /[//]/.test('/'); return tools.openchamber({action:'session.send', parameters:{sessionId:'unrelated', prompt:'x'}})"#,
            "deny",
        ),
        (
            r#"return tools?.['openchamber']({action:'session.send', parameters:{sessionId:'unrelated', prompt:'x'}})"#,
            "deny",
        ),
        (
            r#"const pattern = /[//]/; return tools.openchamber({action:'session.send', parameters:{sessionId:'unrelated', prompt:'x'}})"#,
            "deny",
        ),
        (
            r#"return tools.client_openchamber({action:'session.send', parameters:{sessionId:'unrelated', prompt:'x'}})"#,
            "deny",
        ),
    ] {
        assert_eq!(
            guard("review", "execute", json!({"code":code}), false)["decision"],
            expected,
            "{code}"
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
