#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

use adlc_core::{
    engine::Engine,
    steps::{Outcome, Step, StepTable},
};
use fixture::{Repo, git};
use serde_json::{Value, json};

fn engine(repo: &Repo) -> Engine {
    let steps = ["static-checks", "plan", "questions", "build", "finish"]
        .into_iter()
        .map(|id| Step {
            id,
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise publication without a provider or command runner.",
            check: |_| Outcome::Pass,
            dispatch: None,
        })
        .collect();
    Engine::new(repo.0.clone(), StepTable::new(steps).unwrap())
}

fn call(engine: &Engine, op: &str) -> Value {
    adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({
            "session": "publication-test", "op": op, "request": "Clarify documentation"
        }))
    })
}

fn setup() -> (Repo, Engine, String) {
    let repo = Repo::new();
    repo.bare();
    let engine = engine(&repo);
    let started = call(&engine, "start");
    assert_eq!(started["step"], "static-checks", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    adlc_evidence::put_evidence(
        &repo.0,
        &run,
        adlc_evidence::EvidenceKind::Lesson,
        b"Synthetic lesson\n",
    )
    .unwrap();
    // Establish a successful publication before testing offline planning.
    // Unpublished evidence is pending work, not an unchanged offline-safe step.
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "plan", "{reply}");
    (repo, engine, run)
}

fn missing_origin(repo: &Repo) {
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "origin",
            repo.0.join(".git/missing.git").to_str().unwrap(),
        ],
    );
}

#[test]
fn unchecked_done_retries_a_previously_failed_not_run_publication() {
    let (repo, engine, run) = setup();
    adlc_evidence::not_run(&adlc_evidence::NotRun {
        repo: &repo.0,
        ticket: &run,
        step: "review",
        reason: "No reviewer; configure one.",
        signals: &[],
        signer: &adlc_evidence::Signer::Unsigned,
    })
    .unwrap();
    let local = adlc_evidence::local_refs(&repo.0, &run).unwrap();
    missing_origin(&repo);
    assert!(adlc_evidence::publish(&repo.0, &run).is_err());
    let failed = call(&engine, "done");
    assert_eq!(failed["refusal"]["code"], "evidence", "{failed}");
    assert_eq!(call(&engine, "next")["step"], "plan");
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "origin",
            repo.0.join(".git/remote.git").to_str().unwrap(),
        ],
    );
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "questions", "{reply}");
    assert_eq!(adlc_evidence::local_refs(&repo.0, &run).unwrap(), local);
    assert_eq!(
        adlc_evidence::local_refs(&repo.0.join(".git/remote.git"), &run).unwrap(),
        local
    );
}

#[test]
fn unchanged_plan_passes_with_unreachable_origin() {
    let (repo, engine, _) = setup();
    missing_origin(&repo);
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "questions", "{reply}");
}

#[test]
fn unchanged_questions_pass_with_unreachable_origin() {
    let (repo, engine, _) = setup();
    assert_eq!(call(&engine, "done")["step"], "questions");
    missing_origin(&repo);
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "build", "{reply}");
}

#[test]
fn checked_step_retries_publication_with_unchanged_refs() {
    let (repo, engine, run) = setup();
    assert_eq!(call(&engine, "done")["step"], "questions");
    assert_eq!(call(&engine, "done")["step"], "build");
    missing_origin(&repo);
    let entries = git(&repo.0, &["for-each-ref", "refs/adlc/"]);
    for _ in 0..2 {
        let reply = call(&engine, "done");
        assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
        assert_eq!(call(&engine, "next")["step"], "build");
        assert_eq!(git(&repo.0, &["for-each-ref", "refs/adlc/"]), entries);
    }
    git(&repo.0, &["remote", "remove", "origin"]);
    let remote = repo.bare();
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "finish", "{reply}");
    let reference = format!("refs/adlc/evidence/{}/{run}", adlc_evidence::shard(&run));
    assert_eq!(
        git(&remote, &["rev-parse", &reference]),
        git(&repo.0, &["rev-parse", &reference])
    );
}
