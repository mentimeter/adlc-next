mod support;
use adlc_conformance::core;
use adlc_core::{engine::Engine, steps};
use serde_json::{Value, json};
use std::path::Path;
use support::{BIN, scratch_repo};

fn engine() -> (std::path::PathBuf, Engine) {
    let repo = scratch_repo("adapter-ops");
    let engine = Engine::new(repo.clone(), steps::builtin());
    (repo, engine)
}
fn ask(e: &Engine, session: &str, op: &str, extra: Value) -> Value {
    let mut req = extra;
    req["session"] = json!(session);
    req["op"] = json!(op);
    support::handle(e, &req)
}
fn turn(e: &Engine, session: &str) -> Value {
    ask(e, session, "turn-ended", json!({}))
}
fn started(e: &Engine) -> Value {
    let r = ask(e, "s-1", "start", json!({"request":"Synthetic change"}));
    assert_eq!(r["ok"], true, "{r}");
    r
}
#[test]
fn serve_adapter_vectors_pass() {
    core::run_serve_vectors(Path::new(BIN), Path::new(env!("CARGO_TARGET_TMPDIR")));
}
#[test]
fn command_text_with_arguments_starts_a_run() {
    let (_, e) = engine();
    let text = "Keep  two spaces\nand a newline";
    let r = ask(&e, "s-1", "command", json!({"arguments": text}));
    assert_eq!(r["ok"], true, "{r}");
    let text_out = r["text"].as_str().unwrap();
    assert!(
        text_out.contains(text) && text_out.contains("adlc_next") && text_out.contains("start"),
        "{r}"
    );
    for command in ["settings", "bug-report"] {
        assert!(
            ask(&e, "s-1", "command", json!({"arguments":command}))["text"]
                .as_str()
                .unwrap()
                .contains("not built yet")
        );
    }
}
#[test]
fn command_text_without_arguments_resumes() {
    let (_, e) = engine();
    let r = ask(&e, "s-1", "command", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["text"].as_str().unwrap().contains("next"));
}
#[test]
fn turn_ended_nudges_only_the_owner() {
    let (_, e) = engine();
    let started = started(&e);
    assert_eq!(started["step"], "plan");
    assert_eq!(turn(&e, "other"), json!({"ok":true,"nudge":null}));
    let r = turn(&e, "s-1");
    assert_eq!(r["ok"], true, "{r}");
    assert!(
        r["nudge"].as_str().is_some_and(|s| s.contains("`plan`")),
        "{r}"
    );
    assert_eq!(turn(&e, "other"), json!({"ok":true,"nudge":null}));
}
#[test]
fn turn_ended_stops_after_three_nudges_per_step() {
    let (repo, e) = engine();
    let r = started(&e);
    assert_eq!(r["step"], "plan");
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`plan`"),
            "{reply}"
        );
    }
    assert!(turn(&e, "s-1")["nudge"].is_null());
    support::planning::write_plan(&repo, r["run"].as_str().unwrap());
    let first = ask(&e, "s-1", "done", json!({}));
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    let advanced = ask(&e, "s-1", "done", json!({}));
    assert_eq!(advanced["ok"], true, "{advanced}");
    assert_eq!(advanced["step"], "questions", "{advanced}");
    assert_eq!(advanced["waitingFor"], "agent", "{advanced}");
    for _ in 0..3 {
        let reply = turn(&e, "s-1");
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(
            reply["nudge"].as_str().unwrap().contains("`questions`"),
            "{reply}"
        );
    }
    assert!(turn(&e, "s-1")["nudge"].is_null());
}
#[test]
fn turn_ended_after_resume_nudges_the_new_session() {
    let (_, e) = engine();
    started(&e);
    ask(&e, "s-2", "next", json!({}));
    assert!(turn(&e, "s-1")["nudge"].is_null());
    assert!(turn(&e, "s-2")["nudge"].is_string());
}
#[test]
fn turn_ended_while_waiting_for_owner_is_silent() {
    let (_, e) = engine();
    started(&e);
    for _ in 0..3 {
        ask(&e, "s-1", "done", json!({}));
    }
    assert_eq!(turn(&e, "s-1"), json!({"ok":true,"nudge":null}));
}
#[test]
fn start_records_capabilities() {
    let (repo, e) = engine();
    let caps = json!({"toolHook":true,"subagents":true,"modelPerDispatch":true,"turnEnded":true,"questions":true,"notifications":false,"commandExpansion":true});
    let r = ask(
        &e,
        "s-1",
        "start",
        json!({"request":"Synthetic change","capabilities":caps}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let path = repo
        .join(".git/adlc-next/runs")
        .join(r["run"].as_str().unwrap())
        .join("state.json");
    let state: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(state["capabilities"], caps);
}
#[test]
fn start_refuses_capabilities_that_are_not_booleans() {
    let (_, e) = engine();
    let r = ask(
        &e,
        "s-1",
        "start",
        json!({"request":"x","capabilities":{"toolHook":"yes"}}),
    );
    support::model::assert_refusal(&r, "bad-request");
}
#[test]
fn start_refuses_unknown_capabilities_and_non_objects() {
    for caps in [json!({"invented":true}), json!([]), json!(null)] {
        let (_, e) = engine();
        let r = ask(
            &e,
            "s-1",
            "start",
            json!({"request":"x","capabilities":caps}),
        );
        support::model::assert_refusal(&r, "bad-request");
    }
}
#[test]
fn turn_ended_outside_a_repository_is_silent() {
    // Cargo's target folder is inside the checkout, so it is not outside git.
    let scratch = adlc_conformance::fixture::Scratch::new(
        &std::env::temp_dir().join("opencode"),
        "turn-outside-repository",
    )
    .unwrap();
    assert!(adlc_core::git::discover(&scratch.path).is_err());
    let e = Engine::new(scratch.path.clone(), steps::builtin());
    assert_eq!(turn(&e, "s-1"), json!({"ok":true,"nudge":null}));
}
