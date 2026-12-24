use crate::fixture as signing_fixture;
use crate::support;

use adlc_conformance::core::Serve;
use adlc_conformance::model_stub::Stub;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

fn serve(repo: &Path, stub: &Stub, key: &str) -> Serve {
    support::signing::signal_repo(repo);
    let commit = adlc_conformance::test_env::git()
        .args([
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "Fixture",
        ])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(commit.status.success());
    Serve::start_with_env(
        Path::new(support::BIN),
        repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "signals-fixture"),
            ("ADLC_AI_GATEWAY_URL", &stub.url()),
            ("AI_GATEWAY_API_KEY", key),
        ],
    )
    .unwrap()
}

fn ask(serve: &mut Serve, op: &str, mut fields: Value) -> Value {
    fields["id"] = json!(op);
    fields["op"] = json!(op);
    fields["session"] = json!("signals-adapter");
    let reply = serve
        .ask(&fields.to_string(), Duration::from_secs(30))
        .unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    reply
}

#[test]
fn turn_ended_uses_the_minimal_run_step_and_its_nudge_counter() {
    if signing_fixture::isolated(
        "signals_adapter::turn_ended_uses_the_minimal_run_step_and_its_nudge_counter",
    ) {
        return;
    }
    let repo = support::scratch_repo("signals-adapter-minimal");
    let answer = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"none","reason":"docs"},
        {"signal":"unclear-request","verdict":"none","reason":"clear"}
    ]});
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub, &["test", "key"].join("-"));
    // The harness judge answers; the gateway key is never used.
    let started = adlc_conformance::core::HarnessJudge::answering([answer]).ask(
        &mut serve,
        json!({"id":"start","op":"start","session":"signals-adapter","request":"Edit README.md"}),
        Duration::from_secs(30),
    );
    assert_eq!(started["step"], "minimal", "{started}");
    assert!(stub.requests().is_empty());
    for _ in 0..3 {
        let reply = ask(&mut serve, "turn-ended", json!({}));
        assert!(reply["nudge"].as_str().unwrap().contains("`minimal`"));
    }
    let round = ask(&mut serve, "turn-ended", json!({}));
    assert!(
        round["nudge"]
            .as_str()
            .unwrap()
            .contains("ADLC gave the agent 3 more reminders"),
        "{round}"
    );
    let state: Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(
            ".git/adlc-next/runs/{}/state.json",
            started["run"].as_str().unwrap()
        )))
        .unwrap(),
    )
    .unwrap();
    assert!(state["nudges"].get("minimal").is_none());
    assert!(state["nudges"].get("plan").is_none());
    assert!(
        state["questions"].as_array().is_none_or(Vec::is_empty),
        "{state}"
    );
    assert!(stub.requests().is_empty());
}

#[test]
fn missing_execution_checks_allow_planning_but_still_require_the_owner() {
    if signing_fixture::isolated(
        "signals_adapter::missing_execution_checks_allow_planning_but_still_require_the_owner",
    ) {
        return;
    }
    let repo = support::scratch_repo("signals-adapter-owner-gate");
    let stub = Stub::start(vec![]);
    let mut serve = serve(&repo, &stub, "");
    let started = ask(&mut serve, "start", json!({"request":"Synthetic change"}));
    assert_eq!(started["step"], "plan");
    assert_eq!(started["waitingFor"], "agent");
    support::planning::write_plan(&repo, started["run"].as_str().unwrap());
    let first = serve
        .ask(
            &json!({"id":"plan-first","op":"done","session":"signals-adapter"}).to_string(),
            Duration::from_secs(30),
        )
        .unwrap();
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    let questions = ask(&mut serve, "done", json!({}));
    assert_eq!(questions["step"], "questions");
    assert_eq!(questions["waitingFor"], "agent");
    let approval = ask(&mut serve, "done", json!({}));
    assert_eq!(approval["step"], "plan-approval");
    support::signing::approve_signal_plan(&repo, started["run"].as_str().unwrap());
    ask(&mut serve, "next", json!({}));
    let blocked = ask(&mut serve, "done", json!({}));
    assert_eq!(blocked["step"], "plan-approval");
    assert_eq!(blocked["waitingFor"], "owner");
    let missing = blocked["questions"].as_array().unwrap();
    for step in ["test-first", "build", "mutation", "review"] {
        assert!(missing.iter().any(|q| q["id"] == format!("not-run-{step}")));
    }
    assert!(ask(&mut serve, "turn-ended", json!({}))["nudge"].is_null());
    assert_eq!(ask(&mut serve, "status", json!({}))["finished"], false);
    assert!(stub.requests().is_empty());
}
