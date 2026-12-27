//! Contract 7.2: test-first names changes it cannot commit.
use crate::fixture;
use adlc_conformance::core::{self, Serve};
use adlc_conformance::model_stub::Stub;
use serde_json::{Value, json};
use std::time::Duration;

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    // The signal judge answers through the harness at start: a behavior change, and a clear request.
    let answer = (op == "start").then(core::behavior_change_verdict);
    core::HarnessJudge::answering(answer).ask(serve, input, Duration::from_secs(90))
}

#[test]
fn test_first_out_of_scope_refusal_contract() {
    let Some(bin) = core::bin_or_skip("test_first_out_of_scope_refusal_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let stub = Stub::start(vec![]);
    let key = ["synthetic", "key"].join("-");
    let gateway = adlc_conformance::core::loopback_gateway(&repo.0.join(".git"), &stub.url());
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (gateway[0].0, &gateway[0].1),
            (gateway[1].0, &gateway[1].1),
            ("AI_GATEWAY_API_KEY", &key),
        ],
    )
    .unwrap();
    let started = ask(
        &mut serve,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(
        &repo.0,
        &[
            "commit",
            "-qm",
            "chore(plan): synthetic plan",
            "--",
            &folder,
        ],
    );
    let approval = ask(&mut serve, "done", json!({}));
    // A full run waits for a person's plan approval (contract §6).
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    core::approve_plan(&bin, &repo.0, run, &approval, |op, fields| {
        ask(&mut serve, op, fields)
    });
    let planned = ask(&mut serve, "done", json!({}));
    // Without subagents the premortem records "not run" and passes in the same done.
    assert_eq!(planned["step"], "test-first", "{planned}");
    std::fs::write(repo.0.join("Cargo.lock"), "generated\n").unwrap();
    let reply = ask(&mut serve, "done", json!({}));
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        "Cannot record `test-first`: changes outside this step's commit scope: Cargo.lock.",
        "{reply}"
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Remove any of these changes you made, then retry done. If done creates them again, tell the owner: stop the run, then on the base branch commit these files or add them to a committed .gitignore, and start again.",
        "{reply}"
    );
    for count in 1..=3 {
        let repeat = ask(&mut serve, "done", json!({}));
        assert_eq!(repeat["refusal"]["code"], "uncommitted-changes", "{repeat}");
        assert_eq!(
            repeat["refusal"]["message"], reply["refusal"]["message"],
            "{repeat}"
        );
        let status = ask(&mut serve, "status", json!({}));
        assert_eq!(status["flail"]["count"], count, "{status}");
    }
    let packet = ask(&mut serve, "next", json!({}));
    assert_eq!(
        packet["questions"][0]["id"], "handover-test-first",
        "{packet}"
    );
    assert_eq!(
        packet["questions"][0]["options"],
        json!(["retry", "stop"]),
        "{packet}"
    );
    let text = packet["questions"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("Files outside this step's commit scope are still changed after repeated tries: Cargo.lock. If the agent made these changes, reply retry so it can remove them. If done or the test command creates them, commit them or add them to a committed .gitignore on the base branch, then reply stop and start a new run; retry will not help."),
        "{packet}"
    );
    assert!(
        text.starts_with("**ADLC needs your decision: files outside the change.**"),
        "{packet}"
    );
    assert!(
        !text
            .split("<details>")
            .next()
            .unwrap()
            .contains("Reply with one choice"),
        "{packet}"
    );
}
