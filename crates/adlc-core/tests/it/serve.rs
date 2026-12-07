//! `adlc-next serve` as a process: ids, ok, refusals, bad input.

use crate::support;

use adlc_conformance::core;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use support::model::assert_refusal;
use support::{BIN, scratch_repo};

const TIMEOUT: Duration = Duration::from_secs(30);

#[test]
fn approve_announces_a_work_budget_before_its_final_reply() {
    let repo = scratch_repo("serve-approve-budget");
    let engine = adlc_core::engine::Engine::new(repo.path.clone(), adlc_core::steps::planning());
    let request = json!({"id":"approve","session":"s-1","op":"approve","question":"approval-example","reply":"Looks good","replyBudget":true});
    let mut output = Vec::new();
    adlc_core::serve::serve(&engine, format!("{request}\n").as_bytes(), &mut output).unwrap();
    let frames: Vec<Value> = std::str::from_utf8(&output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_eq!(frames[0], json!({"id":"approve","replyTimeoutMs":600000}));
    assert_eq!(frames[1]["id"], "approve");
    assert_refusal(&frames[1], "no-run");
}

#[test]
fn stop_is_not_a_serve_operation() {
    let repo = scratch_repo("serve-stop");
    let mut serve = core::Serve::start(Path::new(BIN), &repo).unwrap();
    let reply = ask(
        &mut serve,
        r#"{"id":"stop","session":"holder","op":"stop"}"#,
    );
    assert_eq!(reply["id"], "stop");
    assert_refusal(&reply, "unknown-op");
}

#[test]
fn serve_echoes_id_and_ok() {
    let repo = scratch_repo("serve-echo");
    let inputs = [
        json!({ "id": "a-1", "session": "s-1", "op": "next" }),
        json!({ "id": 7, "session": "s-1", "op": "status" }),
        json!({ "id": "a-3", "session": "s-1", "op": "start", "request": "Do a thing" }),
    ];
    let replies = core::run_jsonl(Path::new(BIN), &["serve"], Some(&repo), &inputs, TIMEOUT)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(replies.len(), 3);
    for (input, reply) in inputs.iter().zip(&replies) {
        assert_eq!(reply["id"], input["id"], "{reply}");
        assert!(reply["ok"].is_boolean(), "{reply}");
    }
    assert_eq!(replies[0]["ok"], false, "no run yet");
    assert_eq!(replies[2]["ok"], true, "{}", replies[2]);
}

fn ask(serve: &mut core::Serve, line: &str) -> Value {
    serve.ask(line, TIMEOUT).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn unknown_op_is_refused_with_next() {
    let repo = scratch_repo("serve-unknown-op");
    let mut serve = core::Serve::start(Path::new(BIN), &repo).unwrap();
    let reply = ask(
        &mut serve,
        r#"{"id":"u-1","session":"s-1","op":"no-such-op"}"#,
    );
    assert_eq!(reply["id"], "u-1");
    assert_refusal(&reply, "unknown-op");
    let next = reply["refusal"]["next"].as_str().unwrap();
    for op in [
        "start", "next", "done", "answer", "approve", "confirm", "status", "why",
    ] {
        assert!(next.contains(op), "{next}");
    }
}

#[test]
fn bad_json_gets_null_id_and_serve_keeps_going() {
    let repo = scratch_repo("serve-bad-json");
    let mut serve = core::Serve::start(Path::new(BIN), &repo).unwrap();
    let reply = ask(&mut serve, "{not json");
    assert!(reply["id"].is_null(), "{reply}");
    assert_refusal(&reply, "bad-json");
    let reply = ask(&mut serve, "[1, 2]");
    assert!(reply["id"].is_null(), "{reply}");
    assert_refusal(&reply, "bad-request");
    let reply = ask(
        &mut serve,
        r#"{"id":"b-2","session":"s-1","op":"start","request":"Still alive"}"#,
    );
    assert_eq!(reply["id"], "b-2");
    assert_eq!(reply["ok"], true, "{reply}");
}

#[test]
fn unknown_and_missing_op_list_every_op() {
    let repo = scratch_repo("serve-every-op");
    let mut serve = core::Serve::start(Path::new(BIN), &repo).unwrap();
    for (line, code) in [
        (
            r#"{"id":"unknown","session":"s-1","op":"no-such-op"}"#,
            "unknown-op",
        ),
        (r#"{"id":"missing","session":"s-1"}"#, "bad-request"),
    ] {
        let reply = ask(&mut serve, line);
        assert_refusal(&reply, code);
        let next = reply["refusal"]["next"].as_str().unwrap();
        for op in [
            "start",
            "next",
            "done",
            "answer",
            "approve",
            "confirm",
            "status",
            "why",
            "tool-before",
            "command",
            "turn-ended",
        ] {
            assert!(next.contains(op), "missing {op}: {next}");
        }
    }
}

#[test]
fn missing_session_is_refused() {
    let repo = scratch_repo("serve-no-session");
    let mut serve = core::Serve::start(Path::new(BIN), &repo).unwrap();
    let reply = ask(&mut serve, r#"{"id":"m-1","op":"next"}"#);
    assert_eq!(reply["id"], "m-1");
    assert_refusal(&reply, "bad-request");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("session")
    );
}
