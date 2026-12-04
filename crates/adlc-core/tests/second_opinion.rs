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
/// The last value keeps the eval folder, if any, until the caller drops it.
fn run(
    check: fn(&CheckCtx) -> Outcome,
    signal: &str,
) -> (
    Repo,
    Engine,
    String,
    Option<adlc_conformance::fixture::Scratch>,
) {
    run_with_eval(check, signal, false)
}
fn run_with_eval(
    check: fn(&CheckCtx) -> Outcome,
    signal: &str,
    eval: bool,
) -> (
    Repo,
    Engine,
    String,
    Option<adlc_conformance::fixture::Scratch>,
) {
    run_from(Repo::default(), check, signal, eval)
}
/// A run whose base also holds `config` as `.adlc/config.json`. Second opinion reads its
/// model settings from the run base.
fn run_with_base_config(
    check: fn(&CheckCtx) -> Outcome,
    signal: &str,
    config: &str,
) -> (
    Repo,
    Engine,
    String,
    Option<adlc_conformance::fixture::Scratch>,
) {
    let mut repo = Repo::default();
    repo.write(".adlc/config.json", config);
    commit(&repo);
    repo.base = support::git(&repo.top, &["rev-parse", "HEAD"]);
    std::fs::write(repo.dir.join("base"), &repo.base).unwrap();
    run_from(repo, check, signal, false)
}
fn run_from(
    repo: Repo,
    check: fn(&CheckCtx) -> Outcome,
    signal: &str,
    eval: bool,
) -> (
    Repo,
    Engine,
    String,
    Option<adlc_conformance::fixture::Scratch>,
) {
    let folder = eval.then(|| adlc_conformance::fixture::Scratch::temp("second-opinion-eval"));
    let mode = folder.as_ref().map(|folder| {
        let path = folder.canonicalize().unwrap().join("config.json");
        std::fs::write(
            &path,
            json!({"schema":"adlc.eval/1","notRun":{"policy":"continue"}}).to_string(),
        )
        .unwrap();
        adlc_core::eval::EvalMode::load(&repo.top, &path).unwrap()
    });
    let engine = Engine::new(
        repo.top.clone(),
        StepTable::new(vec![Step {
            check,
            ..adlc_core::second_opinion_step::step()
        }])
        .unwrap(),
    )
    .with_eval(mode);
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
    (repo, engine, run, folder)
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

/// Finds a high bug in `src/a.rs` until the file holds a good fix.
fn until_good(ctx: &CheckCtx) -> Outcome {
    let text = std::fs::read_to_string(ctx.top.join("src/a.rs")).unwrap_or_default();
    let answer = if text.contains("good") {
        json!({"findings":[]})
    } else {
        json!({"findings":[{"severity":"high","path":"src/a.rs","line":1,"text":"Synthetic bug"}]})
    };
    adlc_core::second_opinion_step::check_with_provider(ctx, Some(&support::FixedReply(answer)))
}
fn commit(repo: &Repo) {
    support::git(&repo.top, &["add", "."]);
    support::git(
        &repo.top,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Synthetic work",
        ],
    );
}
fn verdict(repo: &Repo, run: &str, outcome: &str) {
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state: Value =
        serde_json::from_slice(&std::fs::read(dir.join("second-opinion.json")).unwrap()).unwrap();
    let verdicts = state["results"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["findings"].as_array().unwrap())
        .map(|f| json!({"id":f["id"],"verdict":outcome,"reason":"Checked synthetic behavior","checked":{"paths":[f["path"]],"commands":[{"command":"cargo test","exit":0}]}}))
        .collect::<Vec<_>>();
    repo.write(
        &format!(".adlc/changes/{run}/second-opinion-verdicts.json"),
        &json!({"verdicts":verdicts}).to_string(),
    );
    commit(repo);
}
fn answer(engine: &Engine, text: &str) -> Value {
    adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({"session":"second-fixture","op":"answer","question":"handover-second-opinion","text":text}))
    })
}
fn next(engine: &Engine) -> Value {
    adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({"session":"second-fixture","op":"next"}))
    })
}
/// Confirm and fix once per round until the rounds limit (2) hands over.
fn second_opinion_at_rounds_limit(last_fix: &str) -> (Repo, Engine, String) {
    let (repo, engine, run, _eval) = run(until_good, "sensitive-code");
    for fix in ["bad fix\n", last_fix] {
        assert_eq!(done(&engine)["dispatch"]["role"], "verifier");
        verdict(&repo, &run, "confirmed");
        assert_eq!(done(&engine)["dispatch"]["role"], "fixer");
        repo.write("src/a.rs", fix);
        commit(&repo);
    }
    (repo, engine, run)
}
fn handover_question(reply: &Value) -> &Value {
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let question = &reply["questions"][0];
    assert_eq!(question["id"], "handover-second-opinion", "{reply}");
    question
}

#[test]
fn second_opinion_rounds_limit_offers_another_round_and_a_clean_round_passes() {
    let (repo, engine, run) = second_opinion_at_rounds_limit("good fix\n");
    let reply = done(&engine);
    let question = handover_question(&reply);
    assert_eq!(question["options"], json!(["another round", "stop"]));
    let text = question["text"].as_str().unwrap();
    assert!(text.contains("rounds limit"), "{text}");
    assert!(
        text.contains(
            "`another round` to raise the rounds limit by one and re-review the last fix"
        ) && text.contains("`stop` to stop the run"),
        "{text}"
    );
    let reply = answer(&engine, "another round");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(next(&engine)["questions"].is_null());
    let reply = done(&engine);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        !reply.to_string().contains("handover-second-opinion"),
        "{reply}"
    );
    let chain = adlc_evidence::read_chain(&repo.top, &run).unwrap();
    let results = chain
        .iter()
        .map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(bytes).unwrap())
        .filter(|s| s.predicate.step == "second-opinion")
        .map(|s| s.predicate.result)
        .collect::<Vec<_>>();
    assert_eq!(
        results,
        [
            adlc_evidence::StepResult::NeedsAttention,
            adlc_evidence::StepResult::Pass
        ]
    );
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_core::second_opinion_step::load(&dir, "second-opinion")
        .unwrap()
        .unwrap();
    assert_eq!((state.round, state.limit, state.granted_rounds), (3, 3, 1));
}

#[test]
fn one_another_round_answer_grants_one_second_opinion_round() {
    let (repo, engine, run) = second_opinion_at_rounds_limit("still bad\n");
    handover_question(&done(&engine));
    assert_eq!(answer(&engine, "Another Round")["waitingFor"], "agent");
    assert_eq!(done(&engine)["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(done(&engine)["dispatch"]["role"], "fixer");
    repo.write("src/a.rs", "still bad again\n");
    commit(&repo);
    let reply = done(&engine);
    let question = handover_question(&reply);
    assert_eq!(question["options"], json!(["another round", "stop"]));
    // The first answer is spent: nothing starts a fourth round by itself.
    handover_question(&next(&engine));
    assert_eq!(
        done(&engine)["refusal"]["code"],
        "waiting-for-owner",
        "the old answer must not grant this round"
    );
    handover_question(&next(&engine));
    let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
    let state = adlc_core::second_opinion_step::load(&dir, "second-opinion")
        .unwrap()
        .unwrap();
    assert_eq!((state.round, state.granted_rounds), (3, 1));
    assert!(state.at_rounds_limit());
    let stopped = answer(&engine, "stop");
    assert!(stopped["step"].is_null(), "{stopped}");
    assert!(
        stopped["instruction"].as_str().unwrap().contains("stopped"),
        "{stopped}"
    );
}

#[test]
fn second_opinion_waits_without_redispatching_a_running_verifier() {
    let (repo, engine, run, _eval) = run(until_good, "sensitive-code");
    assert_eq!(done(&engine)["dispatch"]["role"], "verifier");
    for _ in 0..5 {
        let reply = done(&engine);
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["dispatch"]["role"], "verifier", "{reply}");
        assert_eq!(reply["waitingFor"], "agent", "{reply}");
        assert!(reply["questions"].is_null(), "{reply}");
        let instruction = reply["instruction"].as_str().unwrap();
        assert!(
            instruction.contains("has not written second-opinion-verdicts.json yet"),
            "{reply}"
        );
        assert!(
            instruction.ends_with("Dispatch it again only if it ended without writing the file."),
            "{reply}"
        );
    }
    verdict(&repo, &run, "confirmed");
    assert_eq!(done(&engine)["dispatch"]["role"], "fixer");
}

#[test]
fn second_opinion_waits_for_a_new_verdict_each_round() {
    let (repo, engine, run, _eval) = run(until_good, "sensitive-code");
    assert_eq!(done(&engine)["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "confirmed");
    assert_eq!(done(&engine)["dispatch"]["role"], "fixer");
    repo.write("src/a.rs", "still bad\n");
    commit(&repo);
    assert_eq!(done(&engine)["dispatch"]["role"], "verifier");

    let reply = done(&engine);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(message.contains("second-opinion-verdicts.json"), "{reply}");
    assert!(message.contains("earlier round"), "{reply}");
    let action = reply["refusal"]["next"].as_str().unwrap();
    assert!(
        action.contains("wait for it to return, commit its file, then call done"),
        "{reply}"
    );
    assert!(action.contains("call next"), "{reply}");
    assert!(action.contains("return to the main agent"), "{reply}");
    let packet = next(&engine);
    assert_eq!(packet["dispatch"]["role"], "verifier", "{packet}");
    assert_eq!(
        packet["dispatch"]["title"], "second-opinion · verifier",
        "{packet}"
    );
    assert_eq!(packet["waitingFor"], "agent", "{packet}");
    assert!(packet["questions"].is_null(), "{packet}");

    verdict(&repo, &run, "confirmed");
    assert_eq!(done(&engine)["dispatch"]["role"], "fixer");
}

#[test]
fn dismissed_high_second_opinion_handover_offers_only_stop() {
    let (repo, engine, run, _eval) = run(until_good, "sensitive-code");
    assert_eq!(done(&engine)["dispatch"]["role"], "verifier");
    verdict(&repo, &run, "dismissed");
    let reply = done(&engine);
    assert_eq!(handover_question(&reply)["options"], json!(["stop"]));
    let refused = answer(&engine, "another round");
    assert_eq!(refused["refusal"]["code"], "not-an-answer", "{refused}");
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
    let (repo, engine, run, _eval) = run(unavailable, "sensitive-code");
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
fn eval_not_run_continue_keeps_the_statement_and_successful_done_notice() {
    fn with_notice(ctx: &CheckCtx) -> Outcome {
        let outcome = unavailable(ctx);
        if ctx.on_done {
            let kind = adlc_review::step::Kind::SecondOpinion;
            let mut state = adlc_review::state::load_kind(ctx.state_dir, kind)
                .unwrap()
                .unwrap();
            state.resolution_note = Some("Synthetic statement notice.".into());
            adlc_review::state::save_kind(ctx.state_dir, &state, kind).unwrap();
        }
        outcome
    }
    let (repo, engine, run, _eval) = run_with_eval(with_notice, "sensitive-code", true);
    let reply = done(&engine);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert!(reply["questions"].is_null());
    let notice = reply["notice"].as_str().unwrap();
    assert!(notice.contains("Synthetic statement notice."), "{reply}");
    assert!(
        notice.contains("not-run-second-opinion: continue"),
        "{reply}"
    );
    let statement = statement(&repo, &run);
    assert!(statement.predicate.eval);
    assert!(matches!(
        statement.predicate.result,
        adlc_evidence::StepResult::NotRun { .. }
    ));
    let chain =
        adlc_evidence::check_chain(&repo.top, &run, &adlc_evidence::Verify::Unsigned).unwrap();
    assert!(chain.eval);
    // The eval policy's `continue` adds one eval-marked waiver of that statement.
    assert_eq!(chain.commits.len(), 2);
    assert_eq!(chain.signatures.summary, "eval");
    let entries = adlc_evidence::read_chain(&repo.top, &run).unwrap();
    let waiver: adlc_evidence::Statement = serde_json::from_slice(&entries[1].1).unwrap();
    assert_eq!(waiver.predicate.step, adlc_evidence::WAIVER_STEP);
    assert!(waiver.predicate.eval);
    assert_eq!(
        adlc_evidence::waived(&waiver.predicate.evidence),
        Some((
            "second-opinion",
            adlc_evidence::sha256(&entries[0].1).as_str()
        ))
    );
    assert_eq!(
        adlc_evidence::actor(&repo.top, &entries[1].0).unwrap(),
        "eval"
    );
    let log = std::fs::read_to_string(
        repo.top
            .join(format!(".git/adlc-next/runs/{run}/log.jsonl")),
    )
    .unwrap();
    let answered = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|event| event["event"] == "eval-answer")
        .unwrap();
    assert_eq!(answered["waiver"], json!(entries[1].0), "{answered}");
    let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(last["reply"], reply);
}

#[test]
fn missing_terminal_result_names_second_opinion() {
    let (_repo, engine, _run, _eval) = run(|_| Outcome::Pass, "sensitive-code");
    let reply = done(&engine).to_string();
    assert!(
        reply.contains("Second-opinion has no terminal result"),
        "{reply}"
    );
    assert!(
        reply.contains("Call next to see what second-opinion still needs"),
        "{reply}"
    );
}

#[test]
fn trust_root_statement_names_family_and_model_and_counts_one_spend_call() {
    let (repo, engine, run, _eval) = run_with_base_config(
        clean,
        "trust-root-change",
        r#"{"signing":{"mode":"unsigned"},"models":{"strengths":{"cheap":"acme/small","mid":["acme/mid","openai/medium"],"frontier":"acme/large"}}}"#,
    );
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
