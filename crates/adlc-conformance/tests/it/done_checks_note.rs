//! Contract 6: the build step texts say that the checks at done are ADLC's own runs.
use crate::fixture;
use adlc_conformance::core::{self, Serve};
use adlc_conformance::model_stub::Stub;
use serde_json::{Value, json};
use std::time::Duration;

const NOTE: &str = "The checks at done are ADLC's own runs, not yours. Owner or project rules about what you run locally do not apply to them and are no reason to delay done.";

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    // The signal judge answers through the harness at start: a behavior change, and a clear request.
    let answer = (op == "start").then(core::behavior_change_verdict);
    core::HarnessJudge::answering(answer).ask(serve, input, Duration::from_secs(90))
}

#[test]
fn done_checks_note_contract() {
    let Some(bin) = core::bin_or_skip("done_checks_note_contract") else {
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
    // The first done updates the run fields of the plan files, so commit after it.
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
    for text in [&planned["instruction"], &planned["dispatch"]["brief"]] {
        let text = text.as_str().unwrap_or_else(|| panic!("{planned}"));
        assert!(text.contains(NOTE), "missing the done checks note: {text}");
    }
}
