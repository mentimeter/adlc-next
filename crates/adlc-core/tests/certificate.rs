//! Certificate integration through the public engine and a no-write step.
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixtures;
use adlc_core::engine::Engine;
use adlc_core::steps::{Outcome, Step, StepTable};
use fixtures::{Repo, git};
use serde_json::{Value, json};

fn engine(repo: &Repo) -> Engine {
    Engine::new(
        repo.0.clone(),
        StepTable::new(vec![Step {
            id: "no-write",
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise a no-signal run.",
            check: |_| Outcome::Pass,
        }])
        .unwrap(),
    )
}
fn ask(engine: &Engine, op: &str) -> Value {
    engine.handle(&json!({"session": "test", "op": op, "request": "Check the change"}))
}
fn finish(repo: &Repo) -> (Engine, String) {
    let engine = engine(repo);
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_string();
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(ask(&engine, "status")["finished"], true);
    (engine, run)
}
fn events(repo: &Repo, run: &str) -> Vec<Value> {
    std::fs::read_to_string(
        repo.0
            .join(".git/adlc-next/runs")
            .join(run)
            .join("log.jsonl"),
    )
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .filter(|v: &Value| {
        v["event"]
            .as_str()
            .is_some_and(|s| s.starts_with("certificate"))
    })
    .collect()
}

#[test]
fn no_signal_writes_one_minimal_statement() {
    let repo = Repo::new();
    let head = git(&repo.0, &["rev-parse", "HEAD"]);
    let (engine, run) = finish(&repo);
    let reference = format!("refs/adlc/cert/{run}");
    let tip = git(&repo.0, &["rev-parse", &reference]);
    assert_eq!(git(&repo.0, &["rev-list", "--count", &reference]), "1");
    assert_eq!(
        git(&repo.0, &["ls-tree", "-r", "--name-only", &reference]),
        "statement.json"
    );
    let st: Value = serde_json::from_str(&git(
        &repo.0,
        &["show", &format!("{reference}:statement.json")],
    ))
    .unwrap();
    assert_eq!(st["predicate"]["step"], "minimal");
    assert_eq!(st["subject"][0]["digest"]["gitCommit"], head);
    assert_eq!(git(&repo.0, &["status", "--porcelain"]), "");
    assert_eq!(git(&repo.0, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git(
            &repo.0,
            &["rev-parse", &format!("refs/adlc/reviewed/{run}")]
        ),
        head
    );
    assert_eq!(ask(&engine, "done")["ok"], true);
    assert_eq!(git(&repo.0, &["rev-parse", &reference]), tip);
    assert_eq!(git(&repo.0, &["rev-list", "--count", &reference]), "1");
    assert_eq!(events(&repo, &run).len(), 1);
}

#[test]
fn no_remote_is_logged_and_run_finishes() {
    let repo = Repo::new();
    let (_, run) = finish(&repo);
    let log = events(&repo, &run);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["pushed"], false);
    assert!(log[0]["next"].as_str().unwrap().contains("git push origin"));
}

#[test]
fn push_failure_is_logged_and_run_finishes() {
    let repo = Repo::new();
    git(
        &repo.0,
        &[
            "remote",
            "add",
            "origin",
            repo.0.join("missing.git").to_str().unwrap(),
        ],
    );
    let (_, run) = finish(&repo);
    let log = events(&repo, &run);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["pushed"], false);
    assert!(log[0]["message"].as_str().unwrap().contains("missing.git"));
    assert!(log[0]["next"].as_str().unwrap().contains("git push origin"));
    assert_eq!(
        git(
            &repo.0,
            &["rev-list", "--count", &format!("refs/adlc/cert/{run}")]
        ),
        "1"
    );
}

#[test]
fn unborn_head_is_logged_and_run_finishes() {
    let repo = Repo::empty();
    let (_, run) = finish(&repo);
    let log = events(&repo, &run);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["event"], "certificate-skipped");
    assert!(!log[0]["message"].as_str().unwrap().is_empty());
    assert!(!log[0]["next"].as_str().unwrap().is_empty());
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
}
