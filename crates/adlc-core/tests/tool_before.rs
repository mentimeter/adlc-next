//! `tool-before` against a real run: the step of the session that holds the
//! run decides what that session and its subagents may write.

mod support;

use serde_json::{Value, json};
use support::model::{Call, Model, note_path};

fn tool_before(model: &mut Model, session: &str, parent: Option<&str>, path: &str) -> Value {
    let mut request = json!({
        "session": session,
        "tool": "write",
        "args": { "filePath": path, "content": "x" },
    });
    if let Some(parent) = parent {
        request["parentSession"] = json!(parent);
    }
    model.one(Call::send_with("tool-before", request))
}

#[test]
fn a_step_decides_what_the_session_and_its_subagents_may_write() {
    let mut model = Model::new("tool-before-step");
    let started = model.one(Call::send_with("start", json!({ "request": "Add a note" })));
    let run = started["run"].as_str().expect("run id").to_string();
    let inside = note_path(&run, "stub-one");

    let reply = tool_before(&mut model, "s-1", None, &inside);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["decision"], "allow", "{reply}");

    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["decision"], "deny", "{reply}");
    let (why, next) = (reply["reason"].as_str(), reply["next"].as_str());
    assert!(why.is_some_and(|r| r.contains("src/lib.rs")), "{reply}");
    assert!(next.is_some_and(|n| n.contains(&inside)), "{reply}");

    // A subagent is held to the step of the session that started it.
    let reply = tool_before(&mut model, "child", Some("s-1"), &inside);
    assert_eq!(reply["decision"], "allow", "{reply}");
    let reply = tool_before(&mut model, "child", Some("s-1"), "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");

    // Another step has another mayWrite: the second note is outside this one.
    let reply = tool_before(&mut model, "s-1", None, &note_path(&run, "stub-two"));
    assert_eq!(reply["decision"], "deny", "{reply}");

    // The calls changed nothing: the run is still on its first step, and the
    // subagent did not take it over.
    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "stub-one", "{status}");
    assert_eq!(status["session"], "s-1", "{status}");
}

#[test]
fn with_no_active_run_every_write_is_allowed() {
    let mut model = Model::new("tool-before-no-run");
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["decision"], "allow", "{reply}");
    let reply = tool_before(&mut model, "child", Some("s-1"), "src/lib.rs");
    assert_eq!(reply["decision"], "allow", "{reply}");

    // A run held by one session does not govern an unrelated session.
    model.one(Call::send_with("start", json!({ "request": "x" })));
    let reply = tool_before(&mut model, "stranger", None, "src/lib.rs");
    assert_eq!(reply["decision"], "allow", "{reply}");
}
