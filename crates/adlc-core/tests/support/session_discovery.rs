//! Engine-level checks for planning session discovery.
use serde_json::{Value, json};

/// Send only guard checks; no session action is executed. Session writes must stay
/// in the run's tree (contract section 8, "OpenChamber sessions").
pub fn check_session_calls_pass(mut ask: impl FnMut(&str, Value) -> Value) {
    for (tool, args, expected) in [
        ("execute", json!({"code":"1 + 1"}), "allow"),
        ("execute", json!({"code":"fetch('/x')"}), "allow"),
        ("openchamber", json!({"action":"session.create"}), "deny"),
        ("openchamber", json!({"action":"session.send"}), "deny"),
        (
            "execute",
            json!({"code":r#"return tools.openchamber({"action":"session.fork"})"#}),
            "deny",
        ),
        (
            "execute",
            json!({"code":r#"return tools.openchamber({"action":"pr.watch"})"#}),
            "deny",
        ),
    ] {
        let reply = ask(tool, args.clone());
        assert_eq!(reply["decision"], expected, "{tool}: {args}: {reply}");
    }
}

pub fn check(mut ask: impl FnMut(&str, Option<&str>, &str, Value) -> Value) {
    for (session, parent) in [("s-1", None), ("child", Some("s-1"))] {
        for query in ["approval.express", "owner.away", "planReview.team"] {
            let args = json!({"action":"session.list", "parameters":{"query":query}});
            for (tool, input) in [
                ("openchamber", args.clone()),
                (
                    "execute",
                    json!({"code":format!("return await tools.openchamber({args})")}),
                ),
            ] {
                let reply = ask(session, parent, tool, input);
                assert_eq!(reply["decision"], "allow", "{session} {query}: {reply}");
            }
        }
        let search = json!({"code":r#"return search({"namespace":"openchamber"})"#});
        let reply = ask(session, parent, "execute", search);
        assert_eq!(reply["decision"], "allow", "{session}: {reply}");
        for (args, expected) in [
            (
                json!({"action":"session.list", "parameters":{"query":"approval.express", "command":"adlc-next approve"}}),
                "allow",
            ),
            (
                json!({"action":"session.create", "parameters":{"query":"approval.express"}}),
                "deny",
            ),
            (
                json!({"action":"session.send", "parameters":{"query":"approval.express"}}),
                "deny",
            ),
            (
                json!({"action":"session.fork", "parameters":{"query":"approval.express"}}),
                "deny",
            ),
            (
                json!({"action":"pr.watch", "parameters":{"query":"approval.express"}}),
                "deny",
            ),
            (
                json!({"action":"session.list", "parameters":{"query":"approval.express"}, "extra":true}),
                "deny",
            ),
        ] {
            let reply = ask(session, parent, "openchamber", args.clone());
            assert_eq!(reply["decision"], expected, "{session}: {args}: {reply}");
        }
        for (code, expected) in [
            (
                r#"return search({"namespace":"openchamber"}); fetch("/x")"#,
                "allow",
            ),
            (
                r#"return await tools.openchamber({"action":"session.create","parameters":{"query":"approval.express"}})"#,
                "deny",
            ),
            (
                r#"return await tools.openchamber({"action":"session.list","parameters":{"query":"approval.express adlc-next approve"}})"#,
                "allow",
            ),
            (
                r#"return await tools.openchamber({"action":"session.list","parameters":{"query":"approval.express"}}); fetch("/x")"#,
                "allow",
            ),
        ] {
            let reply = ask(session, parent, "execute", json!({"code":code}));
            assert_eq!(reply["decision"], expected, "{session}: {code}: {reply}");
        }
        // The eval boundary still reads Code Mode code.
        let code = r#"return await tools.openchamber({"action":"session.list","parameters":{"query":"approval.express ADLC_NEXT_EVAL"}})"#;
        let reply = ask(session, parent, "execute", json!({"code":code}));
        assert_eq!(reply["decision"], "deny", "{session}: {code}: {reply}");
    }
    // Even a recognized read must not bypass a loop in the caller's parent chain.
    let args = json!({"action":"session.list", "parameters":{"query":"approval.express"}});
    let reply = ask("s-1", Some("child"), "openchamber", args);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"].as_str().unwrap().contains("parent chain"),
        "{reply}"
    );
}
