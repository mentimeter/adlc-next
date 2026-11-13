#[path = "../../adlc-review/tests/support/mod.rs"]
mod support;
use adlc_core::{
    engine::Engine,
    steps::{self, CheckCtx, Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use support::{Repo, StandIn};

fn clean(ctx: &CheckCtx) -> Outcome {
    adlc_core::second_opinion_step::check_with_provider(ctx, Some(&StandIn::default()))
}
fn unavailable(ctx: &CheckCtx) -> Outcome {
    adlc_core::second_opinion_step::check_with_provider(ctx, None)
}
fn run(check: fn(&CheckCtx) -> Outcome, signal: &str) -> (Repo, Engine, String) {
    let repo = Repo::default();
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check,
            ..adlc_core::second_opinion_step::step()
        }])
        .unwrap(),
    );
    let started = engine
        .handle(&json!({"session":"second-fixture","op":"start","request":"Synthetic change"}));
    let run = started["run"].as_str().unwrap().to_string();
    repo.write(&format!(".adlc/changes/{run}/spec.md"), "Synthetic spec\n");
    repo.write(&format!(".adlc/changes/{run}/ticket.json"), "{}\n");
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    adlc_packs::freeze::accept_planner_ticket(&repo.top, &run, &dir).unwrap();
    let common = repo.top.join(".git");
    let mut state = adlc_core::state::load(&common, &run).unwrap();
    state.signal_base = Some(adlc_core::state::SignalBase {
        base: Some(repo.base.clone()),
        start_head: None,
    });
    adlc_core::state::save_atomic(&dir, &state).unwrap();
    std::fs::write(dir.join("signals.json"), json!({"base":repo.base,"signals":[{"id":signal,"from":"diff","reason":"Synthetic policy"}],"steps":["second-opinion"],"notRun":[],"reviewers":[],"size":"deep"}).to_string()).unwrap();
    repo.write("src/a.rs", "Synthetic change\n");
    support::git(&repo.top, &["add", "."]);
    support::git(
        &repo.top,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Synthetic change",
        ],
    );
    (repo, engine, run)
}
fn done(engine: &Engine) -> Value {
    adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({"session":"second-fixture","op":"done"}))
    })
}
fn statement(repo: &Repo, run: &str) -> adlc_evidence::Statement {
    let chain = adlc_evidence::read_chain(&repo.top, run).unwrap();
    chain
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(bytes).unwrap())
        .find(|statement| statement.predicate.step == "second-opinion")
        .expect("second-opinion statement")
}

#[test]
fn sensitive_schedule_has_second_opinion_after_review_but_behavior_only_does_not() {
    for (signal, expected) in [("sensitive-code", true), ("behavior-change", false)] {
        let repo = Repo::default();
        let signals: adlc_signals::SignalSet = serde_json::from_value(
            json!([{"id":signal,"from":"diff","reason":"Synthetic policy"}]),
        )
        .unwrap();
        let derived = adlc_signals::steps::derive(&signals, &steps::builtin().ids());
        std::fs::write(repo.dir.join("signals.json"), json!({"base":repo.base,"signals":signals,"steps":derived.steps,"notRun":derived.not_run,"reviewers":derived.reviewers,"size":derived.size}).to_string()).unwrap();
        let ids = adlc_core::signals::ids(&repo.dir, &steps::builtin()).unwrap();
        assert_eq!(ids.iter().any(|id| id == "second-opinion"), expected);
        if expected {
            assert!(
                ids.iter().position(|id| id == "review").unwrap()
                    < ids.iter().position(|id| id == "second-opinion").unwrap()
            );
        }
    }
}

#[test]
fn no_key_records_not_run_reason_and_waits_for_owner() {
    let (repo, engine, run) = run(unavailable, "sensitive-code");
    let reply = done(&engine);
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let statement = statement(&repo, &run);
    assert_eq!(statement.predicate.step, "second-opinion");
    let adlc_evidence::StepResult::NotRun { reason } = statement.predicate.result else {
        panic!("expected not-run")
    };
    assert!(
        reason.contains("key") && reason.contains("Set AI_GATEWAY_API_KEY"),
        "{reason}"
    );
}

#[test]
fn missing_terminal_result_names_second_opinion() {
    let (_repo, engine, _run) = run(|_| Outcome::Pass, "sensitive-code");
    let reply = done(&engine).to_string();
    assert!(
        reply.contains("Second-opinion has no terminal result"),
        "{reply}"
    );
    assert!(reply.contains("Finish the second-opinion"), "{reply}");
}

#[test]
fn trust_root_statement_names_family_and_model_and_counts_one_spend_call() {
    let (repo, engine, run) = run(clean, "trust-root-change");
    let reply = done(&engine);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.to_string().contains("reviewers' family"), "{reply}");
    let statement = statement(&repo, &run);
    assert_eq!(statement.predicate.step, "second-opinion");
    assert_eq!(statement.predicate.result, adlc_evidence::StepResult::Pass);
    assert_eq!(statement.predicate.reviewers.len(), 1);
    assert_eq!(statement.predicate.reviewers[0].id, "second-opinion");
    assert!(
        statement.predicate.reviewers[0]
            .model
            .starts_with("openai/")
    );
    assert!(
        statement
            .predicate
            .missing_capabilities
            .contains(&"second-opinion-third-family".into())
    );
    let spend = adlc_models::summary(
        &repo
            .top
            .join(format!(".git/adlc-next/runs/{run}/spend.jsonl")),
    )
    .unwrap();
    assert_eq!(spend.by_step["second-opinion"].calls, 1);
}
