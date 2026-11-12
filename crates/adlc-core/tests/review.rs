#[path = "../../adlc-review/tests/support/mod.rs"]
mod support;
use adlc_core::{
    engine::Engine,
    steps::{self, CheckCtx, Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use support::{Repo, StandIn};

fn check(ctx: &CheckCtx) -> Outcome {
    adlc_core::review_step::check_with_provider(
        ctx,
        Some(&StandIn {
            finding: true,
            ..Default::default()
        }),
    )
}
fn engine(repo: &Repo) -> Engine {
    Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            id: "review",
            instruction: "Call done to review.",
            may_write: &["**"],
            why: "Synthetic review",
            check,
            dispatch: Some(adlc_core::review_step::dispatch),
        }])
        .unwrap(),
    )
}
fn ask(engine: &Engine, op: &str) -> Value {
    engine.handle(&json!({"session":"review-fixture","op":op,"request":"Synthetic change"}))
}
fn start(repo: &Repo, engine: &Engine) -> String {
    let reply = ask(engine, "start");
    let run = reply["run"].as_str().unwrap().to_owned();
    repo.write(&format!(".adlc/changes/{run}/spec.md"), "Synthetic spec\n");
    repo.write(&format!(".adlc/changes/{run}/ticket.json"), "{}\n");
    run
}
fn verdict(repo: &Repo, run: &str, outcome: &str) {
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state: Value =
        serde_json::from_slice(&std::fs::read(dir.join("review.json")).unwrap()).unwrap();
    let verdicts = state["results"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["findings"].as_array().unwrap())
        .map(|f| json!({"id":f["id"],"verdict":outcome,"reason":"Checked synthetic behavior"}))
        .collect::<Vec<_>>();
    let changes = repo.top.join(format!(".adlc/changes/{run}"));
    std::fs::create_dir_all(&changes).unwrap();
    std::fs::write(
        changes.join("review-verdicts.json"),
        json!({"verdicts":verdicts}).to_string(),
    )
    .unwrap();
}
#[test]
fn confirmed_finding_leads_to_fixer_dispatch() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
    verdict(&repo, &run, "confirmed");
    let reply = ask(&engine, "done");
    assert_eq!(reply["dispatch"]["role"], "fixer", "{reply}");
    assert_eq!(reply["waitingFor"], "agent");
    assert!(
        reply["dispatch"]["brief"]
            .as_str()
            .unwrap()
            .contains("fresh context")
    );
}
#[test]
fn dismissed_high_finding_waits_for_owner() {
    let repo = Repo::default();
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    ask(&engine, "done");
    verdict(&repo, &run, "dismissed");
    let reply = ask(&engine, "done");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    assert!(!reply["questions"].as_array().unwrap().is_empty());
    let chain = adlc_evidence::read_chain(&repo.top, &run).unwrap();
    let statement: adlc_evidence::Statement =
        serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert_eq!(
        statement.predicate.result,
        adlc_evidence::StepResult::NeedsAttention
    );
    let reviewer = statement
        .predicate
        .reviewers
        .iter()
        .find(|r| r.id == "correctness")
        .unwrap();
    assert_eq!(reviewer.dismissed, 1);
    assert_eq!(reviewer.needs_person, 1);
}
#[test]
fn review_stops_after_configured_rounds() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        r#"{"review":{"rounds":1},"signing":{"mode":"unsigned"}}"#,
    );
    let engine = engine(&repo);
    let run = start(&repo, &engine);
    repo.write("src/a.rs", "changed\n");
    ask(&engine, "done");
    verdict(&repo, &run, "confirmed");
    assert_eq!(ask(&engine, "done")["dispatch"]["role"], "fixer");
    repo.write("src/a.rs", "fixed\n");
    let reply = ask(&engine, "done");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state: Value =
        serde_json::from_slice(&std::fs::read(dir.join("review.json")).unwrap()).unwrap();
    assert_eq!(state["round"], 1);
    assert_eq!(state["phase"], "owner");
    assert_eq!(
        steps::builtin()
            .ids()
            .iter()
            .filter(|s| **s == "review")
            .count(),
        1
    );
}
