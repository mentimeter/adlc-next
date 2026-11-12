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

/// The root as git prints it, which is the form the core compares against.
fn repository_root(model: &Model) -> String {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&model.repo)
        .output()
        .expect("git is needed for these tests");
    assert!(out.status.success(), "git rev-parse failed");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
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

    // So is a subagent of that subagent, which the harness names only by its
    // own parent: the core follows the link it saw on the child's first call.
    let reply = tool_before(&mut model, "grandchild", Some("child"), &inside);
    assert_eq!(reply["decision"], "allow", "{reply}");
    let reply = tool_before(&mut model, "grandchild", Some("child"), "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");

    // An absolute path is read against the root of the repository.
    let root = repository_root(&model);
    let absolute = |path: &str| format!("{root}/{path}");
    let reply = tool_before(&mut model, "s-1", None, &absolute(&inside));
    assert_eq!(reply["decision"], "allow", "{reply}");
    let reply = tool_before(&mut model, "s-1", None, &absolute("src/lib.rs"));
    assert_eq!(reply["decision"], "deny", "{reply}");
    let reply = tool_before(&mut model, "s-1", None, &format!("{root}/../elsewhere.txt"));
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .is_some_and(|r| r.contains("outside the repository")),
        "{reply}"
    );

    // Another step has another mayWrite: the second note is outside this one.
    let reply = tool_before(&mut model, "s-1", None, &note_path(&run, "stub-two"));
    assert_eq!(reply["decision"], "deny", "{reply}");

    // The calls changed nothing: the run is still on its first step, and no
    // subagent took it over.
    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "stub-one", "{status}");
    let adopted = model
        .log(&run)
        .iter()
        .filter(|entry| entry["event"] == "session-adopted")
        .count();
    assert_eq!(adopted, 0, "a tool-before call must not adopt the run");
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

#[test]
fn a_finished_run_no_longer_governs_its_session() {
    let mut model = Model::new("tool-before-finished");
    let started = model.one(Call::send_with("start", json!({ "request": "x" })));
    let run = started["run"].as_str().expect("run id").to_string();
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");

    for step in ["stub-one", "stub-two", "stub-three"] {
        model.replay(vec![
            Call::write(note_path(&run, step), "finished\n"),
            Call::send("done"),
        ]);
    }
    let status = model.one(Call::send("status"));
    assert_eq!(status["finished"], true, "{status}");
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "allow", "{reply}");
}

#[test]
fn a_stopped_run_no_longer_governs_its_session() {
    let mut model = Model::new("tool-before-stopped");
    model.one(Call::send_with("start", json!({ "request": "x" })));
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "deny", "{reply}");

    // Three refused `done` calls hand the run to the owner, who stops it.
    for _ in 0..3 {
        model.one(Call::send("done"));
    }
    let stopped = model.one(Call::send_with(
        "answer",
        json!({ "question": "handover-stub-one", "text": "stop" }),
    ));
    assert_eq!(stopped["ok"], true, "{stopped}");
    let reply = tool_before(&mut model, "s-1", None, "src/lib.rs");
    assert_eq!(reply["decision"], "allow", "{reply}");
}
#[test]
fn signing_commands_are_denied_even_with_broad_writes() {
    use adlc_paths::decide::{Decision, StepContext, decide};
    let ctx = StepContext {
        harness: "opencode".into(),
        root: "/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec![],
        harness_owned: vec![],
    };
    for command in [
        "adlc-next approve",
        "adlc-next --run T-x approve",
        "sh -c 'adlc-next approve'",
        "git commit-tree -S tree",
        "git update-ref refs/adlc/cert/T-x HEAD",
        "git update-ref --stdin",
    ] {
        assert!(
            matches!(
                decide(&ctx, "bash", &serde_json::json!({"command":command})),
                Decision::Deny { .. }
            ),
            "{command}"
        );
    }
}
