//! Engine-level checks for planning session discovery.
use serde_json::{Value, json};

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
        for args in [
            json!({"action":"session.list", "parameters":{"query":"approval.express", "command":"adlc-next approve"}}),
            json!({"action":"session.create", "parameters":{"query":"approval.express"}}),
            json!({"action":"session.send", "parameters":{"query":"approval.express"}}),
            json!({"action":"session.fork", "parameters":{"query":"approval.express"}}),
            json!({"action":"pr.watch", "parameters":{"query":"approval.express"}}),
            json!({"action":"session.list", "parameters":{"query":"approval.express"}, "extra":true}),
        ] {
            let reply = ask(session, parent, "openchamber", args.clone());
            assert_eq!(reply["decision"], "deny", "{session}: {args}: {reply}");
        }
        for code in [
            r#"return search({"namespace":"openchamber"}); fetch("/x")"#,
            r#"return await tools.openchamber({"action":"session.create","parameters":{"query":"approval.express"}})"#,
            r#"return await tools.openchamber({"action":"session.list","parameters":{"query":"approval.express adlc-next approve"}})"#,
            r#"return await tools.openchamber({"action":"session.list","parameters":{"query":"approval.express ADLC_NEXT_EVAL"}})"#,
            r#"return await tools.openchamber({"action":"session.list","parameters":{"query":"approval.express"}}); fetch("/x")"#,
        ] {
            let reply = ask(session, parent, "execute", json!({"code":code}));
            assert_eq!(reply["decision"], "deny", "{session}: {code}: {reply}");
        }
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
