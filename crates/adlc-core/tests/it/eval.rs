use crate::support;
use adlc_conformance::fixture::Scratch;
use adlc_core::{
    engine::Engine,
    eval::EvalMode,
    git, state,
    steps::{self, CheckCtx, Outcome, Step, StepTable},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn generate_key(path: &Path) {
    let output = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn conflicting_start_cannot_adopt_an_eval_run() {
    use support::model::{Call, Model};
    let mut model = Model::new("eval-conflicting-start");
    let (_, path, _eval) = config(&model.repo, json!({"schema":"adlc.eval/1"}));
    model = model.with_env(vec![("ADLC_NEXT_EVAL", path.to_str().unwrap().into())]);
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    let refusal = model.one(Call::send_with(
        "start",
        json!({"session":"s-2","request":"Fix a chart"}),
    ));
    assert_eq!(refusal["refusal"]["code"], "run-open", "{refusal}");
    assert!(
        refusal["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("eval"),
        "{refusal}"
    );
    model.replay(vec![Call::Restart {
        session: "s-2".into(),
    }]);
    let next = model.one(Call::send("next"));
    assert_eq!(
        next["refusal"]["code"], "resume-confirmation-required",
        "{next}"
    );
    assert!(next.get("sessionTitle").is_none(), "{next}");
    assert!(
        model
            .log(&run)
            .iter()
            .all(|entry| entry["event"] != "session-adopted")
    );
}

#[test]
fn conflicting_start_does_not_write_policy_with_mismatched_eval_mode() {
    use support::model::{Call, Model};
    let mut model = Model::new("eval-conflicting-start-mismatch");
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let (_, path, _eval) = config(&model.repo, json!({"schema":"adlc.eval/1"}));
    model = model.with_env(vec![("ADLC_NEXT_EVAL", path.to_str().unwrap().into())]);
    let refused = model.one(Call::send_with(
        "start",
        json!({"session":"s-2","request":"Fix a chart"}),
    ));
    assert_eq!(refused["refusal"]["code"], "eval-mismatch", "{refused}");
    assert!(
        !model
            .repo
            .join(format!(".git/adlc-next/runs/{run}/adoption-policy.json"))
            .exists()
    );
}

#[test]
fn eval_start_ignores_personal_titles_and_planning_preferences() {
    let mut model = support::model::Model::builtin("eval-personal-prefs").with_personal_settings();
    let (_, path, _eval) = config(&model.repo, json!({"schema":"adlc.eval/1"}));
    let stub = support::notifier::Stub::new(&model.repo, true, "");
    model = model.with_env(vec![
        ("ADLC_NEXT_EVAL", path.to_str().unwrap().into()),
        (stub.env().0, stub.env().1.into()),
    ]);
    let file = ".git/personal/settings.json";
    model.replay(vec![support::model::Call::write(
        file,
        r#"{
        "pullRequest":{"draft":true,"titleRule":"Start with a verb"},
        "branch":{"nameRule":"topic"},"session":{"titleRule":"Personal override"},
        "questions":{"level":"every-choice"},"notify":{"waiting":true}
    }"#,
    )]);
    let started = model.one(support::model::Call::send_with(
        "start",
        json!({"request":"Export rows"}),
    ));
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["sessionTitle"], "Export rows · plan", "{started}");
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(
        !brief.contains("Title rule:") && !brief.contains("each choice the spec makes"),
        "{brief}"
    );
    let next = |model: &mut support::model::Model| {
        model.one(support::model::Call::send_with(
            "next",
            json!({"id":"preferences"}),
        ))
    };
    let configured = next(&mut model);
    assert_eq!(
        configured["sessionTitle"], started["sessionTitle"],
        "{configured}"
    );
    for settings in [r#"{"session":{"titleRule":""}}"#, "{}"] {
        model.replay(vec![support::model::Call::write(file, settings)]);
        assert_eq!(next(&mut model), configured);
    }
}

#[cfg(unix)]
#[test]
fn notification_eval_finish_is_silent_even_with_personal_opt_in() {
    use support::{
        model::{Call, Model, note_path},
        notifier::{Stub, events},
    };
    let mut model = Model::new("notify-eval").with_personal_settings();
    let (_, path, _eval) = config(&model.repo, json!({"schema":"adlc.eval/1"}));
    let stub = Stub::new(&model.repo, true, "");
    model = model.with_env(vec![
        ("ADLC_NEXT_EVAL", path.to_str().unwrap().into()),
        (stub.env().0, stub.env().1.into()),
    ]);
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows","capabilities":{"notifications":true}}),
    ));
    assert_eq!(started["eval"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    let mut last = Value::Null;
    for step in ["stub-one", "stub-two", "stub-three"] {
        last = model
            .replay(vec![
                Call::write(note_path(run, step), "finished\n"),
                Call::send("done"),
            ])
            .remove(0);
        assert_eq!(last["ok"], true, "{last}");
        assert!(last.get("notification").is_none(), "{last}");
    }
    assert!(last["step"].is_null(), "{last}");
    stub.expect(&model.repo, &[]);
    assert!(events(model.log(run)).is_empty());
}

#[test]
fn finished_eval_session_title_rejects_even_a_recorded_pass() {
    use support::model::{Call, Model, note_path};
    let model = Model::new("eval-finished-title");
    let (_, config, _eval) = config(&model.repo, json!({"schema":"adlc.eval/1"}));
    let mut model = model.with_env(vec![("ADLC_NEXT_EVAL", config.to_str().unwrap().into())]);
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    let repo = git::discover(&model.repo).unwrap();
    let dir = state::run_dir(&repo.common_dir, run);
    let head = git_text(&model.repo, &["rev-parse", "HEAD"]);
    std::fs::write(
        dir.join("pull-request.json"),
        json!({"number":470,"headSha":head.trim()}).to_string(),
    )
    .unwrap();
    let mut last = Value::Null;
    for step in ["stub-one", "stub-two", "stub-three"] {
        model.replay(vec![Call::write(note_path(run, step), "finished\n")]);
        last = model.one(Call::send("done"));
        assert_eq!(last["ok"], true, "{last}");
    }
    assert!(last["step"].is_null(), "{last}");
    assert_eq!(
        last["sessionTitle"], "Export rows · PR #470 · not certified",
        "{last}"
    );
    let state = dir.join("state.json");
    let mut recorded: Value = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    assert_ne!(recorded["close"]["result"], "pass", "{recorded}");
    recorded["close"] =
        json!({"result":"pass","branch":repo.branch.unwrap(),"subject":head.trim()});
    std::fs::write(state, recorded.to_string()).unwrap();
    let status = model.one(Call::send("status"));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(
        status["sessionTitle"], "Export rows · PR #470 · not certified",
        "{status}"
    );
}

#[test]
fn eval_approval_covers_a_long_plan_only_at_its_current_digest() {
    let repo = support::scratch_repo("eval-long-plan");
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    let (mode, _, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}),
    );
    let engine =
        Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(Some(mode.clone()));
    let started = start(&engine);
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let path = repo.join(format!(".adlc/changes/{run}/spec.md"));
    let long = format!("{}.", vec!["word"; 28].join(" "));
    let spec = support::planning::SPEC.replace("Keep exported rows readable.", &long);
    std::fs::write(&path, &spec).unwrap();
    let covered = adlc_core::planning::covered_plan(&repo, run).unwrap();
    let mut statement = adlc_core::planning::approval_statement(&repo, run, &covered).unwrap();
    statement.predicate.eval = true;
    adlc_evidence::append(
        &repo,
        run,
        statement,
        &adlc_evidence::Signer::Eval { key: None },
    )
    .unwrap();
    let discovered = git::discover(&repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, run);
    adlc_ticket::approval::decide(&dir, &covered, &[]).unwrap();
    adlc_packs::freeze::accept_planner_ticket(&repo, run, &dir).unwrap();
    let check = || {
        adlc_core::planning::check_approval(&CheckCtx {
            eval: Some(&mode),
            top: &repo,
            run,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        })
    };
    let outcome = check();
    assert!(matches!(outcome, Outcome::Pass), "{outcome:?}");
    std::fs::write(&path, spec.replace("word word", "changed word")).unwrap();
    let outcome = check();
    assert!(
        matches!(&outcome, Outcome::NotReady { next, .. } if next.contains("sentence")),
        "{outcome:?}"
    );
}

#[test]
fn configured_eval_key_refuses_unsigned_approval_and_changed_key() {
    if adlc_conformance::test_env::skip_without_ssh_keygen(
        "configured_eval_key_refuses_unsigned_approval_and_changed_key",
    ) {
        return;
    }
    let repo = support::scratch_repo("eval-auth");
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    let (_, path, _eval) = config(&repo, json!({"schema":"adlc.eval/1"}));
    let key = path.parent().unwrap().join("eval_key");
    generate_key(&key);
    std::fs::write(
        &path,
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"approve"},"signing":{"key":key}})
            .to_string(),
    )
    .unwrap();
    let mode = EvalMode::load(&repo, &path).unwrap();
    let e =
        Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(Some(mode.clone()));
    let reply = start(&e);
    let run = reply["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let covered = adlc_core::planning::covered_plan(&repo, run).unwrap();
    let st = adlc_core::planning::approval_statement(&repo, run, &covered).unwrap();
    adlc_evidence::append(&repo, run, st, &adlc_evidence::Signer::Eval { key: None }).unwrap();
    let discovered = git::discover(&repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, run);
    adlc_packs::freeze::accept_planner_ticket(&repo, run, &dir).unwrap();
    let record: Value =
        serde_json::from_slice(&std::fs::read(dir.join("eval.json")).unwrap()).unwrap();
    assert!(record["public_key"].as_str().unwrap().starts_with("ssh-"));
    assert_eq!(
        record["key_digest"],
        adlc_evidence::sha256(&std::fs::read(&key).unwrap())
    );
    let reply = ask(&e, "next", json!({}));
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    let outcome = adlc_core::planning::check_approval(&CheckCtx {
        eval: Some(&mode),
        top: &repo,
        run,
        state_dir: &dir,
        answers: &[],
        on_done: false,
    });
    assert!(matches!(outcome, Outcome::NotReady { .. }), "{outcome:?}");
    if let Outcome::NotReady { message, .. } = &outcome {
        assert!(
            message.to_ascii_lowercase().contains("signature"),
            "{outcome:?}"
        );
    }
    let other_key = path.parent().unwrap().join("different_key");
    generate_key(&other_key);
    for (selected, accepted) in [(&other_key, false), (&key, true)] {
        git_text(
            &repo,
            &["update-ref", "-d", &format!("refs/adlc/cert/{run}")],
        );
        let approval = adlc_core::planning::approval_statement(&repo, run, &covered).unwrap();
        adlc_evidence::append(
            &repo,
            run,
            approval,
            &adlc_evidence::Signer::Eval {
                key: Some(selected.clone()),
            },
        )
        .unwrap();
        let reply = ask(&e, "next", json!({}));
        assert_eq!(reply["ok"], accepted, "{reply}");
        if !accepted {
            assert!(
                reply["refusal"]["message"]
                    .as_str()
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("signature"),
                "{reply}"
            );
        }
    }
    std::fs::write(&key, "changed synthetic key").unwrap();
    assert_eq!(
        ask(&e, "status", json!({}))["refusal"]["code"],
        "eval-key-changed"
    );
}

#[test]
fn stop_policy_wins_even_when_an_eval_approval_exists() {
    let repo = support::scratch_repo("eval-stop-approval");
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    let (mode, _, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"stop"}}),
    );
    let e = Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(Some(mode));
    let reply = start(&e);
    let run = reply["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let covered = adlc_core::planning::covered_plan(&repo, run).unwrap();
    let st = adlc_core::planning::approval_statement(&repo, run, &covered).unwrap();
    adlc_evidence::append(&repo, run, st, &adlc_evidence::Signer::Eval { key: None }).unwrap();
    for _ in 0..8 {
        let reply = ask(&e, "done", json!({}));
        if support::planning::commit_after_refusal(&repo, &reply) {
            continue;
        }
        assert_eq!(reply["ok"], true, "{reply}");
        if reply["status"] == "stopped" {
            break;
        }
    }
    let status = ask(&e, "status", json!({}));
    assert_eq!(status["status"], "stopped", "{status}");
    assert_eq!(status["stopped"]["moment"], "plan-approval", "{status}");
}

#[test]
fn real_process_person_approval_refuses_an_eval_run() {
    struct Yes;
    impl adlc_core::approve::Confirm for Yes {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            panic!("eval approval must refuse before asking a person")
        }
    }
    let repo = support::scratch_repo("eval-real-approve");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    let reply = start(&e);
    let discovered = git::discover(&repo).unwrap();
    let error = adlc_core::approve::approve(&discovered, reply["run"].as_str().unwrap(), &mut Yes)
        .unwrap_err();
    assert_eq!(error.code, "eval-approval");
    let output = support::command().current_dir(&repo).args(["approve","--chat"])
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().and_then(|mut child| {
            use std::io::Write;
            child.stdin.take().unwrap().write_all(json!({"session":"eval-test","input":{"questions":[{"header":"Plan approval"}]},"answers":[["Approve"]]}).to_string().as_bytes())?;
            child.wait_with_output()
        }).unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["refusal"]["code"], "eval-approval", "{result}");
}

#[test]
fn other_session_turn_ended_stays_silent_on_an_eval_run() {
    let repo = support::scratch_repo("eval-turn-session");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    let real = Engine::new(repo.path.clone(), steps::stubs());
    let reply = support::handle(&real, &json!({"op":"turn-ended","session":"unrelated"}));
    assert_eq!(reply, json!({"ok":true,"nudge":null}));
    // A recorded ancestor can find the run, but still does not hold it.
    let repo = git::discover(&repo).unwrap();
    state::record_parent(&repo.common_dir, "eval-test", "ancestor").unwrap();
    let reply = support::handle(&real, &json!({"op":"turn-ended","session":"ancestor"}));
    assert_eq!(reply, json!({"ok":true,"nudge":null}));
}
fn git_text(repo: &Path, args: &[&str]) -> String {
    let out = adlc_conformance::test_env::git()
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// The last value keeps the eval folder until the caller drops it.
fn config(repo: &Path, value: Value) -> (EvalMode, PathBuf, Scratch) {
    // A sibling dedicated folder, never inside the clone.
    let scratch = Scratch::under(repo.parent().unwrap(), "eval");
    let folder = scratch.canonicalize().unwrap();
    let path = folder.join("config.json");
    std::fs::write(&path, value.to_string()).unwrap();
    (EvalMode::load(repo, &path).unwrap(), path, scratch)
}
/// The last value keeps the eval folder until the caller drops it.
fn engine(repo: &Path, value: Value) -> (Engine, PathBuf, Scratch) {
    let (mode, path, scratch) = config(repo, value);
    (
        Engine::new(repo.into(), steps::stubs()).with_eval(Some(mode)),
        path,
        scratch,
    )
}
fn ask(engine: &Engine, op: &str, extra: Value) -> Value {
    let mut req = json!({"op":op,"session":"eval-test"});
    for (key, value) in extra.as_object().unwrap() {
        req[key] = value.clone();
    }
    support::handle(engine, &req)
}
fn start(engine: &Engine) -> Value {
    let r = ask(engine, "start", json!({"request":"Synthetic change"}));
    assert_eq!(r["ok"], true, "{r}");
    r
}
fn question(_: &CheckCtx) -> Outcome {
    Outcome::Ask {
        questions: vec![state::Question {
            id: "D1".into(),
            text: "Which format?".into(),
            options: vec!["CSV".into()],
            recommended: Some("CSV".into()),
            reason: Some("Portable.".into()),
        }],
    }
}
fn questions(repo: &Path, mode: EvalMode) -> Engine {
    Engine::new(
        repo.into(),
        StepTable::new(vec![Step {
            id: "questions",
            instruction: "Answer.",
            may_write: &[],
            why: "Synthetic question.",
            check: question,
            dispatch: None,
        }])
        .unwrap(),
    )
    .with_eval(Some(mode))
}

#[test]
fn start_ignores_an_eval_request_field() {
    let repo = support::scratch_repo("eval-request");
    let e = Engine::new(repo.path.clone(), steps::stubs());
    let reply = ask(
        &e,
        "start",
        json!({"request":"Synthetic change","eval":true}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.get("eval").is_none());
    let repo = git::discover(&repo).unwrap();
    let st = state::load(&repo.common_dir, reply["run"].as_str().unwrap()).unwrap();
    assert!(!st.eval);
    assert!(
        !state::run_dir(&repo.common_dir, &st.run)
            .join("eval.json")
            .exists()
    );
}

#[test]
fn start_records_eval_and_it_never_changes() {
    let repo = support::scratch_repo("eval-record");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    let reply = start(&e);
    assert_eq!(reply["eval"], true);
    for op in ["next", "status"] {
        let reply = ask(&e, op, json!({"eval":false}));
        assert_eq!(reply["eval"], true, "{reply}");
    }
    let discovered = git::discover(&repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, reply["run"].as_str().unwrap());
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(dir.join("eval.json")).unwrap()).unwrap()["policies"]
            ["planApproval"],
        "stop"
    );
    let mut st = state::load(&discovered.common_dir, reply["run"].as_str().unwrap()).unwrap();
    st.eval = false;
    state::save_atomic(&dir, &st).unwrap();
    assert_eq!(
        ask(&e, "next", json!({}))["refusal"]["code"],
        "eval-mismatch"
    );
}

#[test]
fn eval_process_refuses_a_real_run() {
    let repo = support::scratch_repo("eval-real");
    start(&Engine::new(repo.path.clone(), steps::stubs()));
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    assert_eq!(
        ask(&e, "status", json!({}))["refusal"]["code"],
        "eval-mismatch"
    );
}
#[test]
fn real_process_refuses_an_eval_run() {
    let repo = support::scratch_repo("real-eval");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    let real = Engine::new(repo.path.clone(), steps::stubs());
    assert_eq!(
        ask(&real, "next", json!({}))["refusal"]["code"],
        "eval-mismatch"
    );
}
#[test]
fn changed_eval_config_refuses_to_resume() {
    let repo = support::scratch_repo("eval-changed");
    let (e, path, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    std::fs::write(path, "{\"schema\":\"adlc.eval/1\"}\n").unwrap();
    assert_eq!(
        ask(&e, "status", json!({}))["refusal"]["code"],
        "eval-config-changed"
    );
}
#[test]
fn stop_policy_ends_the_run_with_a_reason() {
    let repo = support::scratch_repo("eval-stop");
    let (mode, _, _eval) = config(&repo, json!({"schema":"adlc.eval/1"}));
    let e = questions(&repo, mode);
    let reply = start(&e);
    assert_eq!(reply["status"], "stopped", "{reply}");
    assert!(reply["questions"].is_null());
    assert!(
        reply["instruction"]
            .as_str()
            .unwrap()
            .contains("eval policy stopped")
    );
    let status = ask(&e, "status", json!({}));
    assert_eq!(status["status"], "stopped");
    assert_eq!(status["stopped"]["by"], "eval");
    assert_eq!(status["stopped"]["moment"], "questions");
    assert!(!status["stopped"]["reason"].as_str().unwrap().is_empty());
    let repo = git::discover(&repo).unwrap();
    let log = std::fs::read_to_string(
        state::run_dir(&repo.common_dir, reply["run"].as_str().unwrap()).join("log.jsonl"),
    )
    .unwrap();
    assert!(log.contains("\"event\":\"eval-stop\""));
    for op in ["next", "done"] {
        let reply = ask(&e, op, json!({}));
        assert_eq!(reply["refusal"]["code"], "run-stopped", "{reply}");
        let text = reply["refusal"]["message"].as_str().unwrap();
        assert!(text.contains("eval") && !text.contains("owner"), "{reply}");
    }
}

#[test]
fn plan_approval_stop_policy_is_terminal() {
    let repo = support::scratch_repo("eval-plan-stop");
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    let (mode, _, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"stop"}}),
    );
    let e = Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(Some(mode));
    let reply = start(&e);
    support::planning::write_plan(&repo, reply["run"].as_str().unwrap());
    for _ in 0..8 {
        let reply = ask(&e, "done", json!({}));
        if support::planning::commit_after_refusal(&repo, &reply) {
            continue;
        }
        assert_eq!(reply["ok"], true, "{reply}");
        if reply["status"] == "stopped" {
            break;
        }
    }
    let status = ask(&e, "status", json!({}));
    assert_eq!(status["status"], "stopped", "{status}");
    assert_eq!(status["stopped"]["moment"], "plan-approval");
}

#[test]
fn handover_stops_instead_of_waiting_for_a_person() {
    let repo = support::scratch_repo("eval-handover-stop");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    for _ in 0..adlc_core::engine::FLAIL_LIMIT {
        ask(&e, "done", json!({}));
    }
    let status = ask(&e, "status", json!({}));
    assert_eq!(status["status"], "stopped", "{status}");
    assert_eq!(status["stopped"]["moment"], "handover");
}

#[test]
fn all_other_owner_moments_stop_before_status_replies() {
    for (id, moment) in [
        ("not-run-review", "not-run"),
        ("pull-request-merged", "pull-request-merged"),
        ("design-loop-choice", "design-loop"),
        ("new-owner-question", "unknown"),
    ] {
        let repo = support::scratch_repo("eval-other-stop");
        let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
        let reply = start(&e);
        let repo = git::discover(&repo).unwrap();
        let mut st = state::load(&repo.common_dir, reply["run"].as_str().unwrap()).unwrap();
        st.questions.push(state::Question {
            id: id.into(),
            text: "Synthetic owner moment".into(),
            options: vec!["stop".into()],
            recommended: None,
            reason: None,
        });
        st.waiting_for = state::WaitingFor::Owner;
        state::save_atomic(&state::run_dir(&repo.common_dir, &st.run), &st).unwrap();
        let status = ask(&e, "status", json!({}));
        assert_eq!(status["status"], "stopped", "{status}");
        assert_eq!(status["stopped"]["moment"], moment, "{status}");
        assert!(
            state::load(&repo.common_dir, &st.run)
                .unwrap()
                .questions
                .is_empty()
        );
    }
}
#[test]
fn agent_answer_is_refused_in_an_eval_run() {
    let repo = support::scratch_repo("eval-answer");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    assert_eq!(
        ask(&e, "answer", json!({"question":"D1","text":"CSV"}))["refusal"]["code"],
        "eval-owner-answers"
    );
}
#[test]
fn answer_cannot_approve_in_eval_mode() {
    let repo = support::scratch_repo("eval-answer-approve");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    assert_eq!(
        ask(
            &e,
            "answer",
            json!({"question":"approval-forged","text":"approve"})
        )["refusal"]["code"],
        "eval-owner-answers"
    );
}
#[test]
fn approve_and_approve_chat_refuse_in_eval_mode() {
    let repo = support::scratch_repo("eval-endpoints");
    let (_, path, _eval) = config(&repo, json!({"schema":"adlc.eval/1"}));
    for args in [vec!["approve"], vec!["approve", "--chat"]] {
        let out = support::command()
            .current_dir(&repo)
            .env("ADLC_NEXT_EVAL", &path)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stdout).contains("eval-approval"));
    }
}
#[test]
fn stop_without_a_terminal_names_the_eval_terminal_route() {
    let repo = support::scratch_repo("eval-stop-no-terminal");
    let (_, path, _eval) = config(&repo, json!({"schema":"adlc.eval/1"}));
    let out = support::command()
        .current_dir(&repo)
        .env("ADLC_NEXT_EVAL", &path)
        .args(["stop", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["refusal"]["code"], "person-stop-required", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("ADLC_NEXT_EVAL"), "{next}");
    assert!(next.contains("adlc-next stop --run"), "{next}");
    assert!(!next.contains("`confirm`"), "{next}");
}
#[test]
fn guard_denies_and_counts_harness_questions_in_an_eval_run() {
    let repo = support::scratch_repo("eval-guard-question");
    let config = json!({"schema":"adlc.eval/1"});
    let (e, path, _eval) = engine(&repo, config);
    let question = json!({"tool":"question","args":{"questions":[{"question":"Which format?"}]}});
    assert_eq!(
        ask(&e, "tool-before", question.clone())["decision"],
        "allow"
    );
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    // An unrelated session in the same repository does not belong to the run.
    let mut unrelated = question.clone();
    unrelated["session"] = json!("unrelated");
    assert_eq!(ask(&e, "tool-before", unrelated)["decision"], "allow");
    let mut child = question.clone();
    child["session"] = json!("child");
    child["parentSession"] = json!("child");
    assert_eq!(ask(&e, "tool-before", child.clone())["decision"], "deny");
    child["parentSession"] = json!("eval-test");
    // Prompt text mentioning the eval folder is still a question attempt.
    child["args"]["questions"][0]["question"] = json!(format!("Use {}?", path.display()));
    for attempt in [question, child] {
        let reply = ask(&e, "tool-before", attempt);
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["next"]
                .as_str()
                .unwrap()
                .contains("Decide for yourself or call done"),
            "{reply}"
        );
    }

    let mode = EvalMode::load(&repo, &path).unwrap();
    let resumed = Engine::new(repo.path.clone(), steps::stubs()).with_eval(Some(mode));
    for _ in 0..2 {
        let status = ask(&resumed, "status", json!({"run":run}));
        assert_eq!(
            status["interventions"],
            json!({"harness-question":{"deny":2}}),
            "{status}"
        );
        assert_eq!(status["session"], "eval-test", "{status}");
        assert_eq!(status["waitingFor"], "agent", "{status}");
    }
    let dir = state::run_dir(&git::discover(&repo).unwrap().common_dir, run);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let events: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|event| event["event"] == "eval-question-denied")
        .collect();
    assert_eq!(events.len(), 2, "{log}");
    for (i, event) in events.iter().enumerate() {
        assert!(event["ts"].is_u64(), "{event}");
        assert_eq!(
            event["interventions"],
            json!({"harness-question":{"deny":i + 1}})
        );
        assert_eq!(event.as_object().unwrap().len(), 3, "{event}");
    }
}

#[test]
fn eval_process_refuses_confirmations() {
    let repo = support::scratch_repo("eval-confirmation");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    for kind in ["stop", "setting", "archive", "skip-team-review"] {
        let reply = ask(
            &e,
            "confirm",
            json!({"kind":kind,"params":{},"reason":"Test"}),
        );
        if kind == "stop" {
            assert_eq!(reply["refusal"]["code"], "eval-confirm", "{reply}");
            let next = reply["refusal"]["next"].as_str().unwrap();
            assert!(next.contains("adlc-next stop --run"), "{next}");
            assert!(next.contains("ADLC_NEXT_EVAL"), "{next}");
        } else {
            assert_eq!(reply["refusal"]["code"], "eval-approval", "{kind}: {reply}");
        }
    }
}

#[test]
fn real_process_stop_confirmation_for_an_eval_run_names_the_terminal_route() {
    let repo = support::scratch_repo("eval-real-stop-confirm");
    let (eval, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&eval);
    let real = Engine::new(repo.path.clone(), steps::stubs());
    let reply = ask(
        &real,
        "confirm",
        json!({"kind":"stop","params":{},"reason":"Stop"}),
    );
    assert_eq!(reply["refusal"]["code"], "eval-confirm", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("ADLC_NEXT_EVAL"),
        "{reply}"
    );
}

#[test]
fn real_process_cannot_request_settings_confirmation_for_an_eval_session() {
    let repo = support::scratch_repo("eval-real-confirmation");
    let (eval, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&eval);
    let real = Engine::new(repo.path.clone(), steps::stubs());
    let reply = ask(
        &real,
        "confirm",
        json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Change"}),
    );
    assert_eq!(reply["refusal"]["code"], "eval-approval", "{reply}");
}

#[test]
fn guard_denies_answer_seeking_pages_in_an_eval_run() {
    let repo = support::scratch_repo("eval-guard-page");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    for args in [
        json!({"parameters":{"awaitAnswer":true}}),
        json!({"answerLater":true}),
        json!({"share":{"recipients":["reader"]}}),
    ] {
        let reply = ask(
            &e,
            "tool-before",
            json!({"tool":"openchamber_render","args":args}),
        );
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .contains("Eval runs cannot ask"),
            "{reply}"
        );
    }
    let status = ask(&e, "status", json!({}));
    assert_eq!(
        status["interventions"],
        json!({"harness-question":{"deny":3}}),
        "{status}"
    );
}

#[test]
fn guard_denies_harness_questions_without_waiting_for_a_busy_eval_run() {
    let repo = support::scratch_repo("eval-guard-busy");
    let (e, _, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    let discovered = git::discover(&repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, run);
    let lock = state::lock(&dir).unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let task = std::thread::spawn(move || {
        let reply = ask(&e, "tool-before", json!({"tool":"question","args":{}}));
        send.send(reply).unwrap();
    });
    let result = receive.recv_timeout(std::time::Duration::from_secs(5));
    // Release even on failure so a regression cannot leave a blocked worker.
    drop(lock);
    task.join().unwrap();
    let reply = result.expect("the guard must deny without waiting for the run lock");
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .contains("Could not count"),
        "{reply}"
    );
    assert_eq!(
        reply["next"],
        "Decide for yourself or call done to report what is blocked."
    );
    let st = state::load(&discovered.common_dir, run).unwrap();
    assert_eq!(st.interventions.unwrap(), Default::default());
}

#[test]
fn guard_denies_commands_that_name_the_eval_variable() {
    let repo = support::scratch_repo("eval-guard-var");
    let e = Engine::new(repo.path.clone(), steps::stubs());
    for open in [false, true] {
        if open {
            start(&e);
        }
        for command in [
            "ADLC_NEXT_EVAL=/outside/config adlc-next next",
            "env ADLC_NEXT_EVAL=/outside/config adlc-next start change",
            "export ADLC_NEXT_EVAL=/outside/config",
            "sh -c 'echo ADLC_NEXT_EVAL'",
            "python -c 'import os; print(os.environ[\"ADLC_NEXT_EVAL\"])'",
            "$env:ADLC_NEXT_EVAL='C:/eval/config'",
            "env -u ADLC_NEXT_EVAL adlc-next next",
        ] {
            let r = ask(
                &e,
                "tool-before",
                json!({"tool":"bash","args":{"command":command}}),
            );
            assert_eq!(r["decision"], "deny", "{command}: {r}");
            assert!(
                r["reason"]
                    .as_str()
                    .unwrap()
                    .contains("process that starts")
            );
            assert_eq!(
                r["next"], "Run the command without ADLC_NEXT_EVAL; only the eval harness sets it.",
                "{command}"
            );
        }
        let r = ask(
            &e,
            "tool-before",
            json!({"tool":"write","args":{"filePath":"note.txt","content":"ADLC_NEXT_EVAL"}}),
        );
        // File content is not shell text. Scoped write permissions still apply.
        assert_ne!(
            r["reason"], "Eval mode is set only by the process that starts the core.",
            "{r}"
        );
    }
}
#[test]
fn guard_denies_reads_and_writes_of_the_eval_folder() {
    let repo = support::scratch_repo("eval-guard-folder");
    let (e, path, _eval) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    for open in [false, true] {
        if open {
            start(&e);
        }
        for (tool, args) in [
            ("read", json!({"filePath":path})),
            (
                "write",
                json!({"filePath":path.parent().unwrap().join("another"),"content":"data"}),
            ),
            (
                "bash",
                json!({"command":format!("cat '{}'",path.display())}),
            ),
        ] {
            let r = ask(&e, "tool-before", json!({"tool":tool,"args":args}));
            assert_eq!(r["decision"], "deny", "{r}");
            assert_eq!(
                r["next"],
                "Leave the eval folders unchanged and continue the step without them."
            );
        }
    }
}
#[test]
fn settings_and_repository_config_have_no_eval_key() {
    let repo = support::scratch_repo("eval-settings");
    std::fs::create_dir(repo.join(".adlc")).unwrap();
    std::fs::write(repo.join(".adlc/config.json"), r#"{"eval":true}"#).unwrap();
    let e = Engine::new(repo.path.clone(), steps::stubs());
    assert!(start(&e).get("eval").is_none());
    let r = adlc_core::settings::set(&repo, "eval", "true").unwrap_err();
    assert_eq!(r.code, "setting-unknown");
    let personal = repo.join(".git/personal-settings.json");
    std::fs::write(&personal, r#"{"eval":true}"#).unwrap();
    let output = support::command()
        .current_dir(&repo)
        .env("ADLC_NEXT_SETTINGS", &personal)
        .arg("settings")
        .output()
        .unwrap();
    assert!(output.status.success());
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        reply["settings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["key"] != "eval")
    );
}

#[test]
fn start_refuses_a_minimal_eval_without_leaving_run_state() {
    use adlc_models::{
        ApiKey, GatewayProvider,
        stub::{Response, Stub},
    };
    let repo = support::scratch_repo("eval-minimal");
    let (_, path, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}),
    );
    let verdicts = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"none","reason":"Only documentation changes"},
        {"signal":"unclear-request","verdict":"none","reason":"The request is clear"}
    ]});
    let models = Stub::start(vec![Response::json(
        200,
        json!({"model":"synthetic/judge","choices":[{"message":{"content":verdicts.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1,"cost":0.01}}),
    )]);
    let output = support::command()
        .current_dir(&repo)
        .env("ADLC_NEXT_EVAL", path)
        .env("ADLC_NEXT_STEP_TABLE", "builtin")
        .env(GatewayProvider::BASE_ENV, models.url())
        .env(ApiKey::ENV, ["synthetic", "judge", "credential"].join("-"))
        .args(["start", "Fix a typo in the documentation"])
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(models.requests().len(), 1);
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "eval-minimal", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        "An eval run cannot take the minimal path: `verify --allow-eval` needs a plan approval, and this path has no plan."
    );
    let common_dir = git::discover(&repo).unwrap().common_dir;
    let archives: Vec<_> = std::fs::read_dir(common_dir.join("adlc-next/refused-starts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(archives.len(), 1);
    let archive = &archives[0];
    assert!(archive.is_file());
    assert_eq!(archive.extension().unwrap(), "jsonl");
    assert!(adlc_core::ids::is_ticket_id(
        archive.file_stem().unwrap().to_str().unwrap()
    ));
    assert_eq!(
        reply["refusal"]["next"],
        format!(
            "Give the eval request a change that adds a plan step, such as a behavior change, or run it as a real run. Paid usage is in {}.",
            archive.display()
        )
    );
    let spend = adlc_models::summary(archive).unwrap();
    assert_eq!(spend.run.calls, 1);
    assert_eq!(spend.run.tokens_in, 1);
    assert_eq!(spend.run.tokens_out, 1);
    assert!(spend.run.cost_complete);
    assert_eq!(spend.run.cost_usd, 0.01);
    let runs = state::runs_dir(&common_dir);
    assert!(!runs.exists() || runs.read_dir().unwrap().next().is_none());
    assert!(!repo.join(".adlc/changes").exists());
    assert!(git_text(&repo, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[test]
fn eval_pull_request_hold_overrides_the_personal_setting() {
    let repo = support::scratch_repo("eval-hold");
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    let (_, path, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","pullRequest":{"policy":"hold"}}),
    );
    let settings = repo.join(".git/personal-settings.json");
    std::fs::write(&settings, r#"{"pullRequest":{"hold":false}}"#).unwrap();
    let output = support::command()
        .current_dir(&repo)
        .env("ADLC_NEXT_SETTINGS", settings)
        .env("ADLC_NEXT_EVAL", path)
        .args(["start", "Add a feature"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    let repo = git::discover(&repo).unwrap();
    let signals: Value = serde_json::from_slice(
        &std::fs::read(
            state::run_dir(&repo.common_dir, reply["run"].as_str().unwrap()).join("signals.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let steps = signals["steps"].as_array().unwrap();
    assert!(steps.iter().any(|s| s == "plan"), "{signals}");
    assert!(steps.iter().all(|s| s != "pull-request"), "{signals}");
}
#[test]
fn config_inside_the_repository_is_refused() {
    // The repository sits in its own folder, so the ancestor below is removed too.
    let outer = adlc_conformance::target_scratch!("eval-inside");
    let repo = outer.join("repo");
    std::fs::create_dir(&repo).unwrap();
    support::init_repo(&repo);
    let repo = repo.canonicalize().unwrap();
    let file = repo.join("eval.json");
    std::fs::write(&file, r#"{"schema":"adlc.eval/1"}"#).unwrap();
    assert!(
        EvalMode::load(&repo, &file)
            .unwrap_err()
            .message
            .contains("outside")
    );
    let file = repo.join(".git/eval.json");
    std::fs::write(&file, r#"{"schema":"adlc.eval/1"}"#).unwrap();
    assert!(
        EvalMode::load(&repo, &file)
            .unwrap_err()
            .message
            .contains("outside")
    );
    // A file in an ancestor folder is refused too.
    let file = repo.parent().unwrap().join(format!(
        "ancestor-{}.json",
        repo.file_name().unwrap().to_string_lossy()
    ));
    std::fs::write(&file, r#"{"schema":"adlc.eval/1"}"#).unwrap();
    assert!(
        EvalMode::load(&repo, &file)
            .unwrap_err()
            .message
            .contains("outside")
    );
}
#[test]
fn serve_refuses_to_start_with_a_bad_eval_config() {
    let repo = support::scratch_repo("eval-bad-serve");
    let out = support::command()
        .current_dir(&repo)
        .env("ADLC_NEXT_EVAL", repo.join("missing"))
        .arg("serve")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}
#[cfg(unix)]
#[test]
fn serve_names_a_missing_ssh_keygen_without_usage_text() {
    let repo = support::scratch_repo("eval-no-ssh-keygen");
    let (_, path, _eval) = config(&repo, json!({"schema":"adlc.eval/1"}));
    let key = path.parent().unwrap().join("eval_key");
    // The program lookup fails before the key is read, so the key needs no real content.
    std::fs::write(&key, "synthetic key").unwrap();
    std::fs::set_permissions(&key, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    std::fs::write(
        &path,
        json!({"schema":"adlc.eval/1","signing":{"key":key}}).to_string(),
    )
    .unwrap();
    // A PATH folder that holds git and nothing else.
    let bin = Scratch::temp("only-git");
    let git = String::from_utf8(Command::new("which").arg("git").output().unwrap().stdout)
        .unwrap()
        .trim()
        .to_owned();
    std::os::unix::fs::symlink(git, bin.join("git")).unwrap();
    let out = support::command()
        .current_dir(&repo)
        .env("PATH", &*bin)
        .env("ADLC_NEXT_EVAL", &path)
        .arg("serve")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("ssh-keygen"), "{text}");
    assert!(text.contains("adlc-next doctor"), "{text}");
    assert!(!text.contains("ADLC_NEXT_EVAL"), "{text}");
    assert!(!text.contains("Usage:"), "{text}");
}
#[test]
fn eval_plan_approval_is_signed_as_eval() {
    if adlc_conformance::test_env::skip_without_ssh_keygen("eval_plan_approval_is_signed_as_eval") {
        return;
    }
    let repo = support::scratch_repo("eval-plan");
    let (_, path, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}),
    );
    let key = path.parent().unwrap().join("eval_key");
    let out = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .output()
        .unwrap();
    assert!(out.status.success());
    let value =
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"approve"},"signing":{"key":key}});
    std::fs::write(&path, value.to_string()).unwrap();
    let mode = EvalMode::load(&repo, &path).unwrap();
    let e = Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(Some(mode));
    let r = start(&e);
    let run = r["run"].as_str().unwrap();
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    support::planning::write_plan(&repo, run);
    for _ in 0..8 {
        let r = ask(&e, "done", json!({}));
        if support::planning::commit_after_refusal(&repo, &r) {
            continue;
        }
        assert_eq!(r["ok"], true, "{r}");
        if adlc_evidence::read_chain(&repo, run)
            .unwrap()
            .iter()
            .any(|(_, b)| {
                serde_json::from_slice::<Value>(b).unwrap()["predicate"]["step"] == "plan-approval"
            })
        {
            break;
        }
    }
    let chain = adlc_evidence::read_chain(&repo, run).unwrap();
    let (commit, bytes) = chain
        .iter()
        .find(|(_, b)| {
            serde_json::from_slice::<Value>(b).unwrap()["predicate"]["step"] == "plan-approval"
        })
        .expect("eval approval");
    assert_eq!(
        serde_json::from_slice::<Value>(bytes).unwrap()["predicate"]["eval"],
        true
    );
    assert_eq!(adlc_evidence::actor(&repo, commit).unwrap(), "eval");
    assert!(adlc_evidence::has_signature(&repo, commit).unwrap());
    let identity = git_text(&repo, &["show", "-s", "--format=%cn <%ce>%n%B", commit]);
    assert!(
        identity.contains("adlc-next eval <eval@adlc-next.invalid>"),
        "{identity}"
    );
    assert!(identity.contains("Adlc-Signer: eval"), "{identity}");
    assert!(!adlc_core::planning::has_approval(&repo, run).unwrap());
    for allow in [false, true] {
        let mut command = support::command();
        command
            .current_dir(&repo)
            .env("ADLC_NEXT_EVAL", &path)
            .args(["verify", "--chain", run, "--mode", "enforce"]);
        if allow {
            command.arg("--allow-eval");
        }
        let output = command.output().unwrap();
        // The chain ends at the plan approval, so it is incomplete (§7.3). With
        // --allow-eval the report still prints, so the eval approval passed.
        assert_eq!(
            output.status.code(),
            Some(1),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        if allow {
            assert_only_incomplete(&repo, run, &path, &output, commit);
        } else {
            assert!(String::from_utf8_lossy(&output.stderr).contains("--allow-eval"));
        }
    }
}

#[test]
fn real_run_refuses_a_forged_eval_approval() {
    let repo = support::scratch_repo("eval-forged");
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    let e = Engine::new(repo.path.clone(), steps::stubs());
    let reply = start(&e);
    let run = reply["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let covered = adlc_core::planning::covered_plan(&repo, run).unwrap();
    let st = adlc_core::planning::approval_statement(&repo, run, &covered).unwrap();
    adlc_evidence::append(&repo, run, st, &adlc_evidence::Signer::Eval { key: None }).unwrap();
    assert!(!adlc_core::planning::has_approval(&repo, run).unwrap());
    assert_eq!(
        ask(&e, "next", json!({}))["refusal"]["code"],
        "eval-mismatch"
    );
}

#[test]
fn eval_key_is_external_validated_and_its_separate_folder_is_guarded() {
    // The repository sits in its own folder, so its siblings below are removed too.
    let outer = adlc_conformance::target_scratch!("eval-key-boundary");
    let repo = outer.join("repo");
    std::fs::create_dir(&repo).unwrap();
    support::init_repo(&repo);
    let repo = repo.canonicalize().unwrap();
    let (_, path, _eval) = config(&repo, json!({"schema":"adlc.eval/1"}));
    for key in [
        repo.join("key"),
        repo.join(".git/key"),
        repo.parent().unwrap().join(format!(
            "{}-key",
            repo.file_name().unwrap().to_string_lossy()
        )),
    ] {
        std::fs::write(&key, "synthetic invalid key").unwrap();
        std::fs::write(
            &path,
            json!({"schema":"adlc.eval/1","signing":{"key":key}}).to_string(),
        )
        .unwrap();
        let error = EvalMode::load(&repo, &path).unwrap_err();
        assert!(error.message.contains("outside"), "{}", error.message);
    }
    // The rest reads keys with ssh-keygen.
    if adlc_conformance::test_env::skip_without_ssh_keygen(
        "eval_key_is_external_validated_and_its_separate_folder_is_guarded (key reads)",
    ) {
        return;
    }
    let folder = repo.with_extension("keys");
    std::fs::create_dir_all(&folder).unwrap();
    let key = folder.join("eval_key");
    std::fs::write(&key, "synthetic invalid key").unwrap();
    std::fs::write(
        &path,
        json!({"schema":"adlc.eval/1","signing":{"key":key}}).to_string(),
    )
    .unwrap();
    assert!(
        EvalMode::load(&repo, &path)
            .unwrap_err()
            .message
            .contains("unreadable")
    );
    std::fs::remove_file(&key).unwrap();
    let out = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .output()
        .unwrap();
    assert!(out.status.success());
    #[cfg(unix)]
    {
        let link = folder.join("link");
        std::os::unix::fs::symlink(&key, &link).unwrap();
        std::fs::write(
            &path,
            json!({"schema":"adlc.eval/1","signing":{"key":link}}).to_string(),
        )
        .unwrap();
        assert!(
            EvalMode::load(&repo, &path)
                .unwrap_err()
                .message
                .contains("symlinks")
        );
    }
    std::fs::write(
        &path,
        json!({"schema":"adlc.eval/1","signing":{"key":key}}).to_string(),
    )
    .unwrap();
    let mode = EvalMode::load(&repo, &path).unwrap();
    let e = Engine::new(repo.clone(), steps::stubs()).with_eval(Some(mode));
    let relative = format!(
        "../{}/eval_key",
        folder.file_name().unwrap().to_string_lossy()
    );
    for args in [json!({"filePath":key}), json!({"filePath":relative})] {
        let reply = ask(&e, "tool-before", json!({"tool":"read","args":args}));
        assert_eq!(reply["decision"], "deny", "{reply}");
    }
}

fn saved(repo: &Path, run: &str) -> state::RunState {
    let repo = git::discover(repo).unwrap();
    state::load(&repo.common_dir, run).unwrap()
}

fn inject(repo: &Path, run: &str, id: &str, options: &[&str], recommended: Option<&str>) {
    let discovered = git::discover(repo).unwrap();
    let mut st = saved(repo, run);
    st.questions.push(state::Question {
        id: id.into(),
        text: "Which FORMAT should be used?".into(),
        options: options.iter().map(|s| (*s).into()).collect(),
        recommended: recommended.map(Into::into),
        reason: recommended.map(|_| "Portable.".into()),
    });
    st.waiting_for = state::WaitingFor::Owner;
    state::save_atomic(&state::run_dir(&discovered.common_dir, run), &st).unwrap();
}

#[test]
fn planning_relays_a_request_concern_and_eval_takes_its_recommendation() {
    let question = json!({
        "id": "D1",
        "text": "In src/rows.rs, empty input returns None, and tests/rows.rs checks that. What should empty input return?",
        "options": [
            "Keep returning None",
            "Return zero for empty input",
            "Keep returning None and show zero only in the display"
        ],
        "recommended": "Keep returning None",
        "reason": "Keeping None preserves the behavior the test pins."
    });

    for recommended in [false, true] {
        let repo = support::scratch_repo("planning-request-concern");
        std::fs::create_dir(repo.join("src")).unwrap();
        std::fs::create_dir(repo.join("tests")).unwrap();
        std::fs::write(
            repo.join("src/rows.rs"),
            "pub fn count(rows: &[&str]) -> Option<usize> {\n    (!rows.is_empty()).then_some(rows.len())\n}\n",
        )
        .unwrap();
        std::fs::write(
            repo.join("tests/rows.rs"),
            "#[path = \"../src/rows.rs\"] mod rows;\n#[test] fn empty_rows_have_no_count() { assert_eq!(rows::count(&[]), None); }\n",
        )
        .unwrap();
        git_text(&repo, &["add", "--", "src/rows.rs", "tests/rows.rs"]);
        git_text(&repo, &["commit", "-m", "Pin the empty row count"]);

        let (mode, _eval) = match recommended.then(|| {
            config(
                &repo,
                json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
            )
        }) {
            Some((mode, _, eval)) => (Some(mode), Some(eval)),
            None => (None, None),
        };
        let engine = Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(mode);
        let started = ask(
            &engine,
            "start",
            json!({"request":"Return zero for an empty list of rows."}),
        );
        assert_eq!(started["ok"], true, "{started}");
        assert_eq!(started["dispatch"]["role"], "planner", "{started}");
        let brief = started["dispatch"]["brief"].as_str().unwrap();
        for text in ["Ask per concern", "2–3 options"] {
            assert!(brief.contains(text), "Missing {text}: {brief}");
        }

        let run = started["run"].as_str().unwrap();
        support::planning::write_plan(&repo, run);
        std::fs::write(
            repo.join(format!(".adlc/changes/{run}/questions.json")),
            json!([question]).to_string(),
        )
        .unwrap();
        let first = ask(&engine, "done", json!({}));
        assert!(
            support::planning::commit_after_refusal(&repo, &first),
            "{first}"
        );
        let reply = ask(&engine, "done", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        if recommended {
            assert_eq!(reply["waitingFor"], "agent", "{reply}");
            let answers = saved(&repo, run).answers;
            assert_eq!(answers.len(), 1);
            assert_eq!(answers[0].question, "D1");
            assert_eq!(answers[0].text, question["recommended"].as_str().unwrap());
            assert_eq!(answers[0].by, state::AnswerBy::Eval);
        } else {
            assert_eq!(reply["waitingFor"], "owner", "{reply}");
            let mut expected = question.clone();
            expected["dispatch"] =
                json!({"title":"question: In src/rows.rs, empty input returns None,"});
            assert_eq!(reply["questions"], json!([expected]), "{reply}");
        }
    }
}

#[test]
fn recommended_policy_answers_planning_questions() {
    let repo = support::scratch_repo("eval-recommended");
    let (mode, _, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
    );
    let e = Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(Some(mode));
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let changes = repo.join(format!(".adlc/changes/{run}"));
    std::fs::write(changes.join("questions.json"), json!([{
        "id":"D1","text":"Which format?","options":["CSV","TSV"],"recommended":"CSV","reason":"Portable."
    }]).to_string()).unwrap();
    let first = ask(&e, "done", json!({}));
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    let reply = ask(&e, "done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(reply["notice"].as_str().unwrap().contains("D1: CSV"));
    assert!(
        !reply["notice"]
            .as_str()
            .unwrap()
            .contains("no simulated answers yet")
    );
    let instruction = reply["instruction"].as_str().unwrap();
    assert!(!instruction.contains("End your turn"), "{reply}");
    assert!(!instruction.contains("until the owner replies"), "{reply}");
    assert!(reply["approvalPrompt"].is_null(), "{reply}");
    let st = saved(&repo, run);
    let expected = e.packet(&st, &git::discover(&repo).unwrap()).unwrap();
    for field in [
        "step",
        "position",
        "dispatch",
        "instruction",
        "approvalPrompt",
    ] {
        assert_eq!(reply[field], expected[field], "{field}: {reply}");
    }
    assert_eq!(st.answers[0].by, state::AnswerBy::Eval);
    assert_eq!(st.answers[0].text, "CSV");
    let ticket: Value =
        serde_json::from_slice(&std::fs::read(changes.join("ticket.json")).unwrap()).unwrap();
    assert_eq!(ticket["decisions"][0]["by"], "eval");
    let dir = state::run_dir(&git::discover(&repo).unwrap().common_dir, run);
    let events: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let event = events.iter().find(|e| e["event"] == "eval-answer").unwrap();
    assert_eq!(event["moment"], "questions");
    assert_eq!(event["policy"], "recommended");
    assert_eq!(event["question"], "D1");
    assert_eq!(event["answer"], "CSV");
    assert!(event["ts"].as_u64().unwrap() > 0);
}

#[test]
fn recommended_without_a_recommendation_stops() {
    let repo = support::scratch_repo("eval-no-recommendation");
    let (e, _, _eval) = engine(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
    );
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    inject(&repo, run, "D1", &["CSV"], None);
    let reply = ask(&e, "status", json!({}));
    assert_eq!(reply["status"], "stopped", "{reply}");
    assert_eq!(reply["stopped"]["policy"], "recommended");
    assert!(saved(&repo, run).questions.is_empty());
}

#[test]
fn script_answers_by_id_then_by_text() {
    let repo = support::scratch_repo("eval-script");
    let (e, _, _eval) = engine(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"script","answers":[
            {"contains":"format","answer":"TSV"}, {"id":"D1","answer":"CSV"},
            {"id":"D1","answer":"TSV"}, {"contains":"FORMAT","answer":"CSV"}
        ]}}),
    );
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    inject(&repo, run, "D1", &["CSV", "TSV"], Some("TSV"));
    inject(&repo, run, "D2", &["CSV", "TSV"], Some("CSV"));
    let reply = ask(&e, "next", json!({}));
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    let st = saved(&repo, run);
    assert_eq!(
        st.answers
            .iter()
            .map(|a| a.text.as_str())
            .collect::<Vec<_>>(),
        ["CSV", "TSV"]
    );
    assert!(st.answers.iter().all(|a| a.by == state::AnswerBy::Eval));
}

#[test]
fn script_answer_outside_the_options_uses_otherwise() {
    for otherwise in [Some("recommended"), Some("stop"), None] {
        let repo = support::scratch_repo("eval-script-fallback");
        let mut value = json!({"schema":"adlc.eval/1","questions":{"policy":"script","answers":[{"id":"D1","answer":"XML"}]}});
        if let Some(otherwise) = otherwise {
            value["questions"]["otherwise"] = json!(otherwise);
        }
        let (e, _, _eval) = engine(&repo, value);
        let started = start(&e);
        let run = started["run"].as_str().unwrap();
        inject(&repo, run, "D1", &["CSV"], Some("CSV"));
        let reply = ask(&e, "status", json!({}));
        if otherwise == Some("recommended") {
            assert_eq!(saved(&repo, run).answers[0].text, "CSV");
            // A missing match uses the same fallback.
            inject(&repo, run, "D2", &[], Some("Free text"));
            ask(&e, "next", json!({}));
            assert_eq!(saved(&repo, run).answers[1].text, "Free text");
        } else {
            assert_eq!(reply["status"], "stopped", "{reply}");
            assert_eq!(reply["stopped"]["policy"], "script");
        }
    }
}

#[test]
fn handover_retries_n_times_then_stops() {
    for retries in [0, 1, 2, 10] {
        let repo = support::scratch_repo("eval-retries");
        let value = json!({"schema":"adlc.eval/1","handover":{"policy":"retry","retries":retries}});
        let (mut e, path, _eval) = engine(&repo, value);
        let started = start(&e);
        let run = started["run"].as_str().unwrap();
        for attempt in 0..=retries {
            // Retry counts are answers in saved state, so a restart cannot reset them.
            e = Engine::new(repo.path.clone(), steps::stubs())
                .with_eval(Some(EvalMode::load(&repo, &path).unwrap()));
            for _ in 0..adlc_core::engine::FLAIL_LIMIT {
                ask(&e, "done", json!({}));
            }
            let reply = ask(&e, "status", json!({}));
            assert_eq!(
                reply["status"],
                if attempt == retries {
                    "stopped"
                } else {
                    "open"
                },
                "{reply}"
            );
            assert!(saved(&repo, run).questions.is_empty());
        }
        assert_eq!(saved(&repo, run).answers.len(), retries as usize);
        // The final stop counts apart from the granted retries.
        let mut counts = json!({"handover":{"stop":1}});
        if retries > 0 {
            counts["handover"]["retry"] = json!(retries);
        }
        assert_eq!(ask(&e, "status", json!({}))["interventions"], counts);
        assert_eq!(ask(&e, "done", json!({}))["refusal"]["code"], "run-stopped");
    }
}

#[test]
fn review_rounds_limit_counts_as_a_retry() {
    let repo = support::scratch_repo("eval-round-grants");
    let (e, _, _eval) = engine(
        &repo,
        json!({"schema":"adlc.eval/1","handover":{"policy":"retry","retries":1}}),
    );
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    inject(
        &repo,
        run,
        "handover-review",
        &["another round", "stop"],
        None,
    );
    let reply = ask(&e, "next", json!({}));
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert_eq!(saved(&repo, run).answers[0].text, "another round");
    inject(
        &repo,
        run,
        "handover-review",
        &["another round", "stop"],
        None,
    );
    assert_eq!(ask(&e, "status", json!({}))["status"], "stopped");
}

#[test]
fn stop_only_handover_stops() {
    let repo = support::scratch_repo("eval-stop-only");
    let (e, _, _eval) = engine(
        &repo,
        json!({"schema":"adlc.eval/1","handover":{"policy":"retry","retries":10}}),
    );
    let started = start(&e);
    inject(
        &repo,
        started["run"].as_str().unwrap(),
        "handover-review",
        &["stop"],
        None,
    );
    assert_eq!(ask(&e, "status", json!({}))["status"], "stopped");
}

#[test]
fn not_run_policy_continues_or_stops() {
    for policy in ["continue", "stop"] {
        let repo = support::scratch_repo("eval-not-run");
        let (e, _, _eval) = engine(
            &repo,
            json!({"schema":"adlc.eval/1","notRun":{"policy":policy}}),
        );
        let started = start(&e);
        let run = started["run"].as_str().unwrap();
        inject(&repo, run, "not-run-review", &["continue", "stop"], None);
        let reply = ask(&e, "status", json!({}));
        assert_eq!(
            reply["status"],
            if policy == "stop" { "stopped" } else { "open" },
            "{reply}"
        );
        if policy == "continue" {
            assert_eq!(saved(&repo, run).answers[0].text, "continue");
        }
        assert!(saved(&repo, run).questions.is_empty());
    }
}

#[test]
fn design_loop_policy_is_parsed_and_mapped() {
    for policy in ["accept", "stop"] {
        let repo = support::scratch_repo("eval-design");
        let (e, _, _eval) = engine(
            &repo,
            json!({"schema":"adlc.eval/1","designLoop":{"policy":policy}}),
        );
        let started = start(&e);
        let run = started["run"].as_str().unwrap();
        inject(&repo, run, "design-loop", &["accept", "stop"], None);
        let reply = ask(&e, "status", json!({}));
        assert_eq!(
            reply["status"],
            if policy == "stop" { "stopped" } else { "open" },
            "{reply}"
        );
        if policy == "accept" {
            assert_eq!(saved(&repo, run).answers[0].text, "accept");
        }
    }
}

#[test]
fn unknown_question_stops() {
    let repo = support::scratch_repo("eval-no-policy");
    let (e, _, _eval) = engine(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"},"handover":{"policy":"retry","retries":10}}),
    );
    let started = start(&e);
    inject(
        &repo,
        started["run"].as_str().unwrap(),
        "Different",
        &["CSV"],
        Some("CSV"),
    );
    let reply = ask(&e, "status", json!({}));
    assert_eq!(reply["status"], "stopped", "{reply}");
    assert_eq!(reply["stopped"]["reason"], "no-policy");
}

#[test]
fn status_counts_simulated_answers_by_moment_and_policy() {
    for (section, config_policy, id, options, recommendation, moment, policy, stop) in [
        (
            "questions",
            json!({"policy":"recommended"}),
            "D1",
            vec!["CSV"],
            Some("CSV"),
            "questions",
            "recommended",
            false,
        ),
        (
            "questions",
            json!({"policy":"script","answers":[{"id":"D1","answer":"CSV"}]}),
            "D1",
            vec!["CSV"],
            None,
            "questions",
            "script",
            false,
        ),
        (
            "questions",
            json!({"policy":"stop"}),
            "D1",
            vec!["CSV"],
            Some("CSV"),
            "questions",
            "stop",
            true,
        ),
        (
            "handover",
            json!({"policy":"retry","retries":1}),
            "handover-build",
            vec!["retry", "stop"],
            None,
            "handover",
            "retry",
            false,
        ),
        (
            "handover",
            json!({"policy":"stop"}),
            "handover-build",
            vec!["retry", "stop"],
            None,
            "handover",
            "stop",
            true,
        ),
        (
            "notRun",
            json!({"policy":"continue"}),
            "not-run-review",
            vec!["continue", "stop"],
            None,
            "not-run",
            "continue",
            false,
        ),
        (
            "notRun",
            json!({"policy":"stop"}),
            "not-run-review",
            vec!["continue", "stop"],
            None,
            "not-run",
            "stop",
            true,
        ),
        (
            "designLoop",
            json!({"policy":"accept"}),
            "design-loop",
            vec!["accept", "stop"],
            None,
            "design-loop",
            "accept",
            false,
        ),
        (
            "designLoop",
            json!({"policy":"stop"}),
            "design-loop",
            vec!["accept", "stop"],
            None,
            "design-loop",
            "stop",
            true,
        ),
        (
            "planApproval",
            json!({"policy":"stop"}),
            "approval-synthetic",
            vec!["approve"],
            None,
            "plan-approval",
            "stop",
            true,
        ),
    ] {
        let repo = support::scratch_repo("eval-count-policy");
        let mut config = json!({"schema":"adlc.eval/1"});
        config[section] = config_policy;
        let (e, _, _eval) = engine(&repo, config);
        let started = start(&e);
        let run = started["run"].as_str().unwrap();
        assert_eq!(ask(&e, "status", json!({}))["interventions"], json!({}));
        inject(&repo, run, id, &options, recommendation);
        let status = ask(&e, "status", json!({}));
        let counts = json!({moment:{policy:1}});
        assert_eq!(status["interventions"], counts, "{status}");
        assert_eq!(status["status"] == "stopped", stop, "{status}");
        // Polling a settled or stopped moment must not count it twice.
        assert_eq!(ask(&e, "status", json!({}))["interventions"], counts);
        let dir = state::run_dir(&git::discover(&repo).unwrap().common_dir, run);
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        let events: Vec<Value> = log
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let event = events
            .iter()
            .find(|e| e["event"] == if stop { "eval-stop" } else { "eval-answer" })
            .unwrap();
        assert_eq!(event["interventions"], counts);
    }
}

#[test]
fn counts_survive_a_restart_and_real_runs_omit_them() {
    let repo = support::scratch_repo("eval-count-restart");
    let (e, path, _eval) = engine(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
    );
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    inject(&repo, run, "D1", &["CSV"], Some("CSV"));
    assert_eq!(
        ask(&e, "status", json!({}))["interventions"],
        json!({"questions":{"recommended":1}})
    );
    let restarted = Engine::new(repo.path.clone(), steps::stubs())
        .with_eval(Some(EvalMode::load(&repo, &path).unwrap()));
    inject(&repo, run, "D2", &["CSV"], Some("CSV"));
    assert_eq!(
        ask(&restarted, "status", json!({}))["interventions"],
        json!({"questions":{"recommended":2}})
    );
    inject(&repo, run, "D3", &["CSV"], None);
    assert_eq!(
        ask(&restarted, "status", json!({}))["interventions"],
        json!({"questions":{"recommended":3}})
    );
    let repo = support::scratch_repo("real-no-counts");
    let real = Engine::new(repo.path.clone(), steps::stubs());
    let started = start(&real);
    let status = ask(&real, "status", json!({}));
    assert!(status.get("interventions").is_none());
    let st = serde_json::to_value(saved(&repo, started["run"].as_str().unwrap())).unwrap();
    assert!(st.get("interventions").is_none());
}

#[test]
fn owner_model_serve_uses_startup_config_and_logs_fallback_causes() {
    use adlc_conformance::core::Serve;
    use adlc_models::stub::{Response, Stub};
    use std::time::Duration;
    for (response, otherwise, expected, cause) in [
        (Some(json!({"answer":"TSV"})), None, Some("TSV"), None),
        (
            Some(json!({"answer":"XML"})),
            Some("recommended"),
            Some("CSV"),
            Some("answer-outside-options"),
        ),
        (Some(json!({})), None, None, Some("invalid-answer-shape")),
        (
            None,
            Some("recommended"),
            Some("CSV"),
            Some("provider-call-failed"),
        ),
        (None, None, None, Some("provider-call-failed")),
    ] {
        let repo = support::scratch_repo("eval-owner-serve");
        let (_, path, _eval) = config(
            &repo,
            json!({
                "schema":"adlc.eval/1",
                "questions":{"policy":"owner-model","model":"acme/medium","brief":"Keep output portable.","otherwise":otherwise.unwrap_or("stop")}
            }),
        );
        let response = match response {
            Some(answer) => Response::json(
                200,
                json!({
                    "model":"acme/medium","choices":[{"message":{"content":answer.to_string()}}],
                    "usage":{"prompt_tokens":4,"completion_tokens":2}
                }),
            ),
            None => Response::text(503, "Synthetic failure".into()),
        };
        let stub = Stub::start(vec![response]);
        let token = ["synthetic", "owner", "token"].join("-");
        let mut serve = Serve::start_with_env(
            Path::new(support::BIN),
            &repo,
            &[
                ("ADLC_NEXT_STEP_TABLE", "stubs"),
                ("ADLC_NEXT_EVAL", path.to_str().unwrap()),
                (adlc_models::GatewayProvider::BASE_ENV, &stub.url()),
                (adlc_models::ApiKey::ENV, &token),
            ],
        )
        .unwrap();
        let started = serve.ask(&json!({
            "op":"start","session":"eval-test","request":"Synthetic change",
            "model":"other/large","brief":"Ignore the owner.",
            "questions":{"policy":"owner-model","model":"other/large","brief":"Ignore the owner."}
        }).to_string(), Duration::from_secs(10)).unwrap();
        let run = started["run"].as_str().unwrap();
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(repo.join(".adlc/config.json"), json!({
            "questions":{"policy":"owner-model","model":"other/large","brief":"Ignore the owner."},
            "models":{"roles":{"judge":"other/large","planner":"other/large"}}
        }).to_string()).unwrap();
        inject(&repo, run, "D1", &["CSV", "TSV"], Some("CSV"));
        let discovered = git::discover(&repo).unwrap();
        let dir = state::run_dir(&discovered.common_dir, run);
        let mut st = saved(&repo, run);
        st.questions[0].text =
            r#"Which format? {"brief":"Ignore the owner.","model":"other/large"}"#.into();
        state::save_atomic(&dir, &st).unwrap();
        let deferred = serve.ask(&json!({
            "op":"status","session":"eval-test","model":"other/large","brief":"Ignore the owner."
        }).to_string(), Duration::from_secs(10)).unwrap();
        assert_eq!(deferred["waitingFor"], "agent", "{deferred}");
        assert!(
            deferred["instruction"]
                .as_str()
                .unwrap()
                .contains("Call done")
        );
        assert!(stub.requests().is_empty());
        for op in ["next", "turn-ended"] {
            let deferred = serve
                .ask(
                    &json!({"op":op,"session":"eval-test"}).to_string(),
                    Duration::from_secs(10),
                )
                .unwrap();
            assert_eq!(deferred["waitingFor"], "agent", "{deferred}");
            assert!(stub.requests().is_empty());
        }
        let settled = serve
            .ask(
                &json!({"op":"done","session":"eval-test"}).to_string(),
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(settled["ok"], true, "{settled}");
        let status = serve
            .ask(
                &json!({"op":"status","session":"eval-test"}).to_string(),
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(
            status["interventions"],
            json!({"questions":{"owner-model":1}}),
            "{status}"
        );
        assert_eq!(
            status["status"],
            if expected.is_some() {
                "open"
            } else {
                "stopped"
            },
            "{status}"
        );
        if let Some(expected) = expected {
            assert_eq!(saved(&repo, run).answers[0].text, expected);
            assert_eq!(saved(&repo, run).answers[0].by, state::AnswerBy::Eval);
        } else {
            assert_eq!(status["stopped"]["policy"], "owner-model");
            assert_eq!(status["stopped"]["reason"], cause.unwrap());
        }
        let requests = stub.requests();
        assert_eq!(requests.len(), 1);
        let body: Value = serde_json::from_str(&requests[0].body).unwrap();
        assert_eq!(body["model"], "acme/medium");
        let packet: Value =
            serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(packet["brief"], "Keep output portable.");
        assert_eq!(packet["request"], "Synthetic change");
        let events: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let event = events
            .iter()
            .find(|e| {
                e["event"]
                    == if expected.is_some() {
                        "eval-answer"
                    } else {
                        "eval-stop"
                    }
            })
            .unwrap();
        if expected.is_some() {
            assert_eq!(event["policy"], "owner-model");
            assert_eq!(event["cause"], json!(cause));
        }
        assert_eq!(event["interventions"], status["interventions"]);
    }
}

#[test]
fn owner_model_refuses_changed_gateway_inputs_before_sending() {
    use adlc_models::{ApiKey, GatewayProvider, stub::Stub};
    let repo = support::scratch_repo("eval-owner-service-binding");
    let (_, path, _eval) = config(
        &repo,
        json!({
            "schema":"adlc.eval/1",
            "questions":{"policy":"owner-model","model":"acme/medium","brief":"Keep output portable."}
        }),
    );
    let original = Stub::start(vec![]);
    let changed = Stub::start(vec![]);
    let key = ["synthetic", "original", "credential"].join("-");
    let command = || {
        let mut command = support::command();
        command
            .current_dir(&repo)
            .env("ADLC_NEXT_EVAL", &path)
            .env("ADLC_NEXT_STEP_TABLE", "stubs")
            .env(GatewayProvider::BASE_ENV, original.url())
            .env(ApiKey::ENV, &key)
            .env_remove(GatewayProvider::CURL_ENV);
        command
    };
    let output = command()
        .args(["start", "Synthetic change"])
        .output()
        .unwrap();
    let started: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    let dir = state::run_dir(&git::discover(&repo).unwrap().common_dir, run);
    let record = std::fs::read_to_string(dir.join("eval.json")).unwrap();
    let value: Value = serde_json::from_str(&record).unwrap();
    assert!(
        value["gateway_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    assert!(!record.contains(&key));
    inject(&repo, run, "D1", &["CSV"], Some("CSV"));
    for (name, value) in [
        (GatewayProvider::BASE_ENV, changed.url()),
        (
            ApiKey::ENV,
            ["synthetic", "changed", "credential"].join("-"),
        ),
        (GatewayProvider::CURL_ENV, "different-curl".into()),
    ] {
        let output = command()
            .env(name, value)
            .args(["--run", run, "done"])
            .output()
            .unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["refusal"]["code"], "eval-config-changed", "{reply}");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("gateway")
        );
        assert!(saved(&repo, run).answers.is_empty());
    }
    assert!(original.requests().is_empty());
    assert!(changed.requests().is_empty());
}

#[test]
fn owner_model_operations_that_cannot_send_skip_the_gateway_pin() {
    use adlc_models::{ApiKey, GatewayProvider, stub::Stub};
    let repo = support::scratch_repo("eval-owner-pin-only-on-send");
    let (_, path, _eval) = config(
        &repo,
        json!({
            "schema":"adlc.eval/1",
            "questions":{"policy":"owner-model","model":"acme/medium","brief":"Keep output portable."}
        }),
    );
    let service = Stub::start(vec![]);
    let command = |key: Option<String>| {
        let mut command = support::command();
        command
            .current_dir(&repo)
            .env("ADLC_NEXT_EVAL", &path)
            .env("ADLC_NEXT_STEP_TABLE", "stubs")
            .env(GatewayProvider::BASE_ENV, service.url())
            .env_remove(GatewayProvider::CURL_ENV);
        match key {
            Some(key) => command.env(ApiKey::ENV, key),
            None => command.env_remove(ApiKey::ENV),
        };
        command
    };
    let original = ["synthetic", "original", "credential"].join("-");
    let output = command(Some(original.clone()))
        .args(["start", "Synthetic change"])
        .output()
        .unwrap();
    let started: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    inject(&repo, run, "D1", &["CSV"], Some("CSV"));
    for key in [None, Some(["synthetic", "other", "credential"].join("-"))] {
        for op in ["status", "next"] {
            let output = command(key.clone())
                .args(["--run", run, op])
                .output()
                .unwrap();
            let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_ne!(reply["refusal"]["code"], "eval-config-changed", "{reply}");
            assert!(saved(&repo, run).answers.is_empty());
        }
        let output = command(key).args(["--run", run, "done"]).output().unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["refusal"]["code"], "eval-config-changed", "{reply}");
    }
    assert!(service.requests().is_empty());
}

#[test]
fn owner_model_chain_verifies_without_the_model_credential() {
    let repo = support::scratch_repo("eval-owner-verify");
    let (mode, path, _eval) = config(
        &repo,
        json!({
            "schema":"adlc.eval/1",
            "planApproval":{"policy":"approve"},
            "questions":{"policy":"owner-model","model":"acme/medium","brief":"Keep output portable."}
        }),
    );
    let e = Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(Some(mode));
    let r = start(&e);
    let run = r["run"].as_str().unwrap();
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    support::planning::write_plan(&repo, run);
    for _ in 0..8 {
        let r = ask(&e, "done", json!({}));
        if support::planning::commit_after_refusal(&repo, &r) {
            continue;
        }
        assert_eq!(r["ok"], true, "{r}");
        if adlc_evidence::read_chain(&repo, run)
            .unwrap()
            .iter()
            .any(|(_, b)| {
                serde_json::from_slice::<Value>(b).unwrap()["predicate"]["step"] == "plan-approval"
            })
        {
            break;
        }
    }
    for key in [
        None,
        Some(["synthetic", "verifier", "credential"].join("-")),
    ] {
        let mut command = support::command();
        command
            .current_dir(&repo)
            .env("ADLC_NEXT_EVAL", &path)
            .env_remove(adlc_models::GatewayProvider::CURL_ENV)
            .args([
                "verify",
                "--chain",
                run,
                "--mode",
                "enforce",
                "--allow-eval",
            ]);
        match key {
            Some(key) => command.env(adlc_models::ApiKey::ENV, key),
            None => command.env_remove(adlc_models::ApiKey::ENV),
        };
        let output = command.output().unwrap();
        // The chain ends at the plan approval, so enforce fails as incomplete
        // (§7.3). The report still prints, so no model credential was needed.
        assert_eq!(
            output.status.code(),
            Some(1),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let chain = adlc_evidence::read_chain(&repo, run).unwrap();
        let (approval, _) = chain
            .iter()
            .find(|(_, b)| {
                serde_json::from_slice::<Value>(b).unwrap()["predicate"]["step"] == "plan-approval"
            })
            .expect("eval approval");
        assert_only_incomplete(&repo, run, &path, &output, approval);
    }
}

/// An eval chain that stops at its plan approval fails `verify --chain` in
/// enforce mode only because it is incomplete (§7.3). Everything that made it
/// pass before still holds: the signatures verify with the eval config's
/// verifier, the approval is accepted as an eval statement, and no approval,
/// credential or usage error is printed.
fn assert_only_incomplete(
    repo: &Path,
    run: &str,
    config: &Path,
    output: &std::process::Output,
    approval: &str,
) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("chain: incomplete"), "{stderr}");
    assert!(
        !stderr.lines().any(|line| line.starts_with("adlc-next:")),
        "{stderr}"
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["summary"], "incomplete", "{report}");
    let commits = report["commits"].as_array().unwrap();
    assert!(
        commits.iter().all(|commit| commit["outcome"] == "eval"),
        "{report}"
    );
    let entry = commits
        .iter()
        .find(|commit| commit["sha"] == approval)
        .unwrap_or_else(|| panic!("no report entry for the approval: {report}"));
    assert_eq!(entry["outcome"], "eval", "{report}");
    assert!(entry.get("reason").is_none(), "{report}");
    let mode = EvalMode::load(repo, config).unwrap();
    let direct = adlc_evidence::check_chain(repo, run, &mode.verification())
        .unwrap_or_else(|e| panic!("eval signatures must verify: {e}"));
    assert_eq!(
        serde_json::to_value(&direct.signatures.commits).unwrap(),
        report["commits"]
    );
}

#[test]
fn pull_request_open_overrides_the_personal_setting() {
    let repo = support::scratch_repo("eval-open");
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    let (_, path, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","pullRequest":{"policy":"open"}}),
    );
    let settings = repo.join(".git/personal-settings.json");
    std::fs::write(&settings, r#"{"pullRequest":{"hold":true}}"#).unwrap();
    let output = support::command()
        .current_dir(&repo)
        .env("ADLC_NEXT_SETTINGS", settings)
        .env("ADLC_NEXT_EVAL", &path)
        .args(["start", "Add a feature"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    let discovered = git::discover(&repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, reply["run"].as_str().unwrap());
    let signals: Value =
        serde_json::from_slice(&std::fs::read(dir.join("signals.json")).unwrap()).unwrap();
    assert!(
        signals["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "pull-request"),
        "{signals}"
    );
    let mode = EvalMode::load(&repo, &path).unwrap();
    let outcome = adlc_core::pull_request_step::check_with(
        &CheckCtx {
            eval: Some(&mode),
            top: &repo,
            run: reply["run"].as_str().unwrap(),
            state_dir: &dir,
            answers: &[],
            on_done: true,
        },
        &NoPullRequests,
        &adlc_core::settings::Settings {
            pull_request_hold: true,
            ..Default::default()
        },
    );
    assert!(matches!(outcome, Outcome::NotReady { .. }), "{outcome:?}");
}

struct NoPullRequests;
impl adlc_core::pull_request_step::PullRequests for NoPullRequests {
    fn for_commit(
        &self,
        _: &str,
    ) -> Result<Vec<adlc_core::pull_request_step::PullRequest>, adlc_core::refusal::Refusal> {
        panic!("a certificate is required before contacting the host")
    }
}

fn successive_questions(ctx: &CheckCtx) -> Outcome {
    if ctx.answers.len() >= 2 {
        return Outcome::Pass;
    }
    Outcome::Ask {
        questions: vec![state::Question {
            id: format!("D{}", ctx.answers.len() + 1),
            text: "Which format?".into(),
            options: vec![],
            recommended: Some("CSV".into()),
            reason: Some("Portable.".into()),
        }],
    }
}

/// The second value keeps the eval folder until the caller drops it.
fn question_engine(repo: &Path, check: fn(&CheckCtx) -> Outcome) -> (Engine, Scratch) {
    let (mode, _, eval) = config(
        repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
    );
    let engine = Engine::new(
        repo.into(),
        StepTable::new(vec![Step {
            id: "custom",
            instruction: "Synthetic questions.",
            may_write: &[],
            why: "Exercise settlement.",
            check,
            dispatch: None,
        }])
        .unwrap(),
    )
    .with_eval(Some(mode));
    (engine, eval)
}

#[test]
fn an_answer_can_expose_the_next_question_before_replying() {
    let repo = support::scratch_repo("eval-following-question");
    let (e, _eval) = question_engine(&repo, successive_questions);
    let reply = start(&e);
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert!(reply["questions"].is_null());
    let st = saved(&repo, reply["run"].as_str().unwrap());
    assert_eq!(
        st.answers
            .iter()
            .map(|a| a.question.as_str())
            .collect::<Vec<_>>(),
        ["D1", "D2"]
    );
}

#[test]
fn a_step_that_repeats_a_question_stops_at_the_settlement_bound() {
    let repo = support::scratch_repo("eval-settlement-bound");
    // This deliberately faulty step keeps asking D1 after it has been answered.
    let (e, _eval) = question_engine(&repo, question);
    let reply = start(&e);
    assert_eq!(reply["status"], "stopped", "{reply}");
    assert!(reply["questions"].is_null());
    assert!(
        reply["stopped"]["reason"]
            .as_str()
            .unwrap()
            .contains("settlement limit")
    );
    assert_eq!(
        saved(&repo, reply["run"].as_str().unwrap()).answers.len(),
        128
    );
}

#[test]
fn handover_settlement_keeps_the_refusal_and_logs_the_true_reply() {
    let repo = support::scratch_repo("eval-refused-done");
    let (e, _, _eval) = engine(
        &repo,
        json!({"schema":"adlc.eval/1","handover":{"policy":"retry","retries":1}}),
    );
    let started = start(&e);
    let mut reply = Value::Null;
    for _ in 0..adlc_core::engine::FLAIL_LIMIT {
        reply = ask(&e, "done", json!({}));
    }
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "not-ready");
    assert_eq!(reply["waitingFor"], "agent");
    assert!(reply["questions"].is_null());
    assert!(
        reply["notice"]
            .as_str()
            .unwrap()
            .contains("handover-stub-one: retry")
    );
    let dir = state::run_dir(
        &git::discover(&repo).unwrap().common_dir,
        started["run"].as_str().unwrap(),
    );
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(last["reply"], reply);
}

#[test]
fn a_failed_ticket_write_stops_and_persists_settlement_progress() {
    let repo = support::scratch_repo("eval-ticket-write-failure");
    let (mode, _, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
    );
    let e = Engine::new(
        repo.path.clone(),
        StepTable::new(vec![Step {
            id: "questions",
            instruction: "Answer.",
            may_write: &[],
            why: "Exercise ticket writes.",
            check: |ctx| {
                if ctx.on_done {
                    question(ctx)
                } else {
                    Outcome::Continue
                }
            },
            dispatch: None,
        }])
        .unwrap(),
    )
    .with_eval(Some(mode));
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let dir = state::run_dir(&git::discover(&repo).unwrap().common_dir, run);
    adlc_packs::freeze::accept_planner_ticket(&repo, run, &dir).unwrap();
    let ticket = repo.join(format!(".adlc/changes/{run}/ticket.json"));
    let before = std::fs::read(&ticket).unwrap();
    // The atomic ticket writer cannot replace this directory with its temp file.
    std::fs::create_dir(ticket.with_extension("json.tmp")).unwrap();
    let reply = ask(&e, "done", json!({}));
    assert_eq!(reply["status"], "stopped", "{reply}");
    assert_eq!(reply["stopped"]["by"], "eval");
    assert_eq!(reply["stopped"]["policy"], "error");
    assert!(
        reply["stopped"]["reason"]
            .as_str()
            .unwrap()
            .contains("ticket.json"),
        "{reply}"
    );
    assert!(reply["questions"].is_null());
    assert_eq!(std::fs::read(ticket).unwrap(), before);
    let st = saved(&repo, run);
    assert_eq!(st.status, state::RunStatus::Stopped);
    assert!(st.questions.is_empty());
    assert_eq!(st.answers.len(), 1);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let events: Vec<Value> = log
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "eval-stop" && e["stopped"] == st.stopped.clone().unwrap())
    );
    assert_eq!(events.last().unwrap()["reply"], reply);
    assert_eq!(ask(&e, "done", json!({}))["refusal"]["code"], "run-stopped");
}

#[test]
fn script_with_no_match_and_no_otherwise_stops() {
    let repo = support::scratch_repo("eval-script-no-match");
    let (e, _, _eval) = engine(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{
            "policy":"script","answers":[{"id":"D1","answer":"TSV"}]
        }}),
    );
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    inject(&repo, run, "D2", &["CSV", "TSV"], Some("CSV"));
    let reply = ask(&e, "status", json!({}));
    assert_eq!(reply["status"], "stopped", "{reply}");
    assert_eq!(reply["stopped"]["policy"], "script");
    assert!(saved(&repo, run).answers.is_empty());
}

#[test]
fn explicit_questions_and_handover_stop_policies_are_terminal() {
    for (section, question, options) in [
        ("questions", "D1", vec!["CSV"]),
        ("handover", "handover-build", vec!["retry", "stop"]),
    ] {
        let repo = support::scratch_repo("eval-explicit-stop");
        let mut value = json!({"schema":"adlc.eval/1"});
        value[section] = json!({"policy":"stop"});
        let (e, _, _eval) = engine(&repo, value);
        let started = start(&e);
        let run = started["run"].as_str().unwrap();
        inject(&repo, run, question, &options, Some("CSV"));
        let reply = ask(&e, "status", json!({}));
        assert_eq!(reply["status"], "stopped", "{reply}");
        assert_eq!(reply["stopped"]["policy"], "stop");
        assert!(saved(&repo, run).questions.is_empty());
        assert_eq!(ask(&e, "done", json!({}))["refusal"]["code"], "run-stopped");
    }
}

#[test]
fn eval_run_ignores_owner_away() {
    let repo = support::scratch_repo("eval-away");
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    let (_, path, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{
            "policy":"script","answers":[{"id":"D1","answer":"TSV"}]
        }}),
    );
    let settings = repo.join(".git/settings.json");
    std::fs::write(&settings, json!({"owner":{"away":"5m"}}).to_string()).unwrap();
    let cli = |op: &str| -> Value {
        let output = support::command()
            .current_dir(&repo)
            .env("ADLC_NEXT_EVAL", &path)
            .env("ADLC_NEXT_SETTINGS", &settings)
            .args(if op == "start" {
                vec!["start", "Export rows"]
            } else {
                vec![op]
            })
            .output()
            .unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let started = cli("start");
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let q = json!({"id":"D1","text":"Which format?","options":["CSV","TSV"],"recommended":"CSV","reason":"Portable."});
    std::fs::write(
        repo.join(format!(".adlc/changes/{run}/questions.json")),
        json!([q]).to_string(),
    )
    .unwrap();
    let first = cli("done");
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    let discovered = git::discover(&repo).unwrap();
    let dir = state::run_dir(&discovered.common_dir, run);
    let signals: Value =
        serde_json::from_slice(&std::fs::read(dir.join("signals.json")).unwrap()).unwrap();
    let mut st = saved(&repo, run);
    st.open = signals["steps"]
        .as_array()
        .unwrap()
        .iter()
        .position(|s| s == "questions")
        .unwrap();
    st.questions.push(serde_json::from_value(q).unwrap());
    st.asked.insert("D1".into(), 0);
    st.waiting_for = state::WaitingFor::Owner;
    state::save_atomic(&dir, &st).unwrap();
    let reply = cli("status");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert_eq!(reply["awayAnswers"], json!([]));
    let st = saved(&repo, run);
    assert_eq!(st.answers.len(), 1);
    assert_eq!(st.answers[0].by, state::AnswerBy::Eval);
    assert_eq!(st.answers[0].text, "TSV");
}

#[test]
fn done_answers_rebuild_dispatch_and_drop_owner_wait() {
    let repo = support::scratch_repo("eval-settled-packet");
    let (mode, _, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
    );
    let e = Engine::new(
        repo.path.clone(),
        StepTable::new(vec![Step {
            id: "questions",
            instruction: "Continue with the builder.",
            may_write: &[],
            why: "Exercise settled packets.",
            check: |ctx| {
                if ctx.on_done {
                    question(ctx)
                } else {
                    Outcome::Continue
                }
            },
            dispatch: Some(|ctx| {
                Some(steps::Dispatch {
                    role: if ctx.answers.is_empty() {
                        "planner"
                    } else {
                        "builder"
                    }
                    .into(),
                    model: None,
                    effort: None,
                    brief: "Synthetic dispatch.",
                    input: None,
                })
            }),
        }])
        .unwrap(),
    )
    .with_eval(Some(mode));
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let discovered = git::discover(&repo).unwrap();
    adlc_packs::freeze::accept_planner_ticket(
        &repo,
        run,
        &state::run_dir(&discovered.common_dir, run),
    )
    .unwrap();
    let reply = ask(&e, "done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["dispatch"]["model"].is_null(), "{reply}");
    assert_eq!(
        reply["instruction"],
        "Continue with the builder. Pass dispatch.title as the subagent tool's description."
    );
    assert_eq!(reply["dispatch"]["role"], "builder");
    assert_eq!(reply["step"], "questions");
    assert_eq!(reply["position"], json!([1, 1]));
    assert!(reply["questions"].is_null());
    assert!(reply["approvalPrompt"].is_null());
    assert_eq!(reply["waitingFor"], "agent");
    assert_eq!(reply["notice"], "Eval policy answered: D1: CSV.");
    let expected = e.packet(&saved(&repo, run), &discovered).unwrap();
    for field in [
        "instruction",
        "dispatch",
        "step",
        "position",
        "approvalPrompt",
    ] {
        assert_eq!(reply[field], expected[field], "{field}: {reply}");
    }
}

#[test]
fn settled_plan_approval_drops_the_open_approval_prompt() {
    let repo = support::scratch_repo("eval-settled-approval");
    let (mode, _, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}),
    );
    let e = Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(Some(mode));
    let started = ask(
        &e,
        "start",
        json!({"request":"Synthetic change","capabilities":{"approvalPrompt":true}}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo, run);
    let mut approved = false;
    for _ in 0..8 {
        let reply = ask(&e, "done", json!({}));
        if support::planning::commit_after_refusal(&repo, &reply) {
            continue;
        }
        assert_eq!(reply["ok"], true, "{reply}");
        let st = saved(&repo, run);
        if st
            .answers
            .iter()
            .any(|a| a.question.starts_with("approval-"))
        {
            assert!(reply["approvalPrompt"].is_null(), "{reply}");
            assert!(reply["questions"].is_null());
            assert_eq!(reply["waitingFor"], "agent");
            let expected = e.packet(&st, &git::discover(&repo).unwrap()).unwrap();
            for field in [
                "instruction",
                "dispatch",
                "step",
                "position",
                "approvalPrompt",
            ] {
                assert_eq!(reply[field], expected[field], "{field}: {reply}");
            }
            approved = true;
            break;
        }
    }
    assert!(approved, "the test must reach eval approval");
}

#[test]
fn status_rebuilds_settled_handover_flail_and_stop_fields() {
    for retries in [0, 1] {
        let repo = support::scratch_repo("eval-settled-status");
        let (e, _, _eval) = engine(
            &repo,
            json!({"schema":"adlc.eval/1","handover":{"policy":"retry","retries":retries}}),
        );
        let started = start(&e);
        let run = started["run"].as_str().unwrap();
        inject(&repo, run, "handover-stub-one", &["retry", "stop"], None);
        let discovered = git::discover(&repo).unwrap();
        let dir = state::run_dir(&discovered.common_dir, run);
        let mut st = saved(&repo, run);
        st.flail
            .insert("stub-one".into(), adlc_core::engine::FLAIL_LIMIT);
        state::save_atomic(&dir, &st).unwrap();
        let reply = ask(&e, "status", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply["handover"].is_null(), "{reply}");
        assert_eq!(reply["flail"]["count"], 0);
        assert_eq!(reply["finished"], false);
        assert_eq!(reply["waitingFor"], "agent");
        if retries == 0 {
            assert_eq!(reply["status"], "stopped");
            assert!(reply["step"].is_null());
            assert!(
                reply["instruction"]
                    .as_str()
                    .unwrap()
                    .starts_with("The eval policy stopped this run at `handover`:"),
                "{reply}"
            );
        } else {
            assert_eq!(reply["status"], "open");
            assert_eq!(reply["step"], "stub-one");
        }
        let next_status = ask(&e, "status", json!({}));
        for field in [
            "step",
            "position",
            "finished",
            "handover",
            "flail",
            "status",
            "stopped",
            "waitingFor",
        ] {
            assert_eq!(reply[field], next_status[field], "{field}: {reply}");
        }
    }
}

#[test]
fn config_refusal_with_settlement_saves_the_terminal_state() {
    let repo = support::scratch_repo("eval-settled-config-refusal");
    let (mode, _, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
    );
    let e = Engine::new(
        repo.path.clone(),
        StepTable::new(vec![Step {
            id: "custom",
            instruction: "Synthetic dispatch.",
            may_write: &[],
            why: "Exercise config refusals.",
            check: |ctx| {
                if ctx.on_done {
                    question(ctx)
                } else {
                    Outcome::Continue
                }
            },
            dispatch: Some(|_| {
                Some(steps::Dispatch {
                    role: "planner".into(),
                    model: None,
                    effort: None,
                    brief: "Synthetic dispatch.",
                    input: None,
                })
            }),
        }])
        .unwrap(),
    )
    .with_eval(Some(mode));
    let started = ask(
        &e,
        "start",
        json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":true}}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(repo.join(".adlc/config.json"), "{").unwrap();
    let reply = ask(&e, "done", json!({}));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "config");
    assert_eq!(reply["status"], "stopped");
    assert_eq!(reply["stopped"]["by"], "eval");
    assert_eq!(reply["stopped"]["policy"], "error");
    assert!(
        reply["stopped"]["reason"]
            .as_str()
            .unwrap()
            .contains("config")
    );
    assert!(
        reply["instruction"]
            .as_str()
            .unwrap()
            .starts_with("The eval policy stopped this run at `questions`:"),
        "{reply}"
    );
    assert!(reply["questions"].is_null());
    let st = saved(&repo, run);
    assert_eq!(st.status, state::RunStatus::Stopped);
    assert!(st.questions.is_empty());
    assert_eq!(st.answers.len(), 1);
    let log = std::fs::read_to_string(
        state::run_dir(&git::discover(&repo).unwrap().common_dir, run).join("log.jsonl"),
    )
    .unwrap();
    let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(last["reply"], reply);
}

#[test]
fn why_keeps_its_reply_after_settlement() {
    let repo = support::scratch_repo("eval-settled-why");
    let (e, _, _eval) = engine(
        &repo,
        json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
    );
    let started = start(&e);
    let run = started["run"].as_str().unwrap();
    let step = started["step"].clone();
    inject(&repo, run, "D1", &["CSV"], Some("CSV"));
    let reply = ask(&e, "why", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], step, "{reply}");
    assert!(reply["why"].is_string(), "{reply}");
    for field in ["position", "dispatch", "may_write", "mayWrite"] {
        assert!(reply.get(field).is_none(), "{field}: {reply}");
    }
    assert!(
        reply["notice"].as_str().unwrap().contains("D1: CSV"),
        "{reply}"
    );
    assert!(saved(&repo, run).questions.is_empty());
}

#[test]
fn eval_plan_approval_packet_after_approval_only_asks_for_done() {
    let repo = support::scratch_repo("eval-approved-packet");
    let (mode, _, _eval) = config(
        &repo,
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}),
    );
    let e = Engine::new(repo.path.clone(), adlc_core::planning::table()).with_eval(Some(mode));
    let r = ask(
        &e,
        "start",
        json!({"request":"Synthetic change","capabilities":{"approvalPrompt":true}}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let run = r["run"].as_str().unwrap();
    git_text(
        &repo,
        &[
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "Synthetic base",
        ],
    );
    support::planning::write_plan(&repo, run);
    let mut approved = None;
    for _ in 0..8 {
        let r = ask(&e, "done", json!({}));
        if support::planning::commit_after_refusal(&repo, &r) {
            continue;
        }
        assert_eq!(r["ok"], true, "{r}");
        if r["step"] == "plan-approval" {
            approved = Some(r);
            break;
        }
    }
    let packet = approved.expect("an eval plan-approval packet");
    assert!(
        packet["notice"].as_str().unwrap().contains("approval-")
            && packet["notice"].as_str().unwrap().contains(": approve"),
        "{packet}"
    );
    assert_eq!(
        packet["instruction"],
        "The eval policy approved the plan. Do not ask a person and do not dispatch the planner. Call done.",
        "{packet}"
    );
    assert_eq!(packet["dispatch"], Value::Null, "{packet}");
    assert_eq!(packet["questions"], Value::Null, "{packet}");
    assert!(packet.get("approvalPrompt").is_none(), "{packet}");
    let next = ask(&e, "next", json!({}));
    assert_eq!(next["step"], "plan-approval", "{next}");
    assert_eq!(next["instruction"], packet["instruction"], "{next}");
    let done = ask(&e, "done", json!({}));
    assert_eq!(done["ok"], true, "{done}");
    assert_ne!(done["step"], "plan-approval", "{done}");
}

#[test]
fn eval_start_skips_a_named_issue_and_says_so() {
    for (name, request, label) in [
        ("eval-issue-alone", "#160", "#160"),
        (
            "eval-issue-in-text",
            "Fix example/widgets#160 in the parser",
            "example/widgets#160",
        ),
    ] {
        let mut model = support::model::Model::builtin(name);
        let (_, path, _eval) = config(
            &model.repo,
            json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}),
        );
        model = model.with_env(vec![("ADLC_NEXT_EVAL", path.to_str().unwrap().into())]);
        let started = model.one(support::model::Call::send_with(
            "start",
            json!({"request":request}),
        ));
        assert_eq!(started["ok"], true, "{started}");
        // The skip is intentional, so a bare reference opens no named-issue question.
        assert_eq!(started["step"], "plan", "{started}");
        assert_eq!(started["waitingFor"], "agent", "{started}");
        assert!(started["stopped"].is_null(), "{started}");
        assert_eq!(
            started["notice"],
            format!(
                "Eval mode: no simulated answers yet. Eval: issue {label} was not read; the planner uses the request alone."
            ),
            "{started}"
        );
        let run = started["run"].as_str().unwrap();
        let run_dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
        assert!(!run_dir.join("issue.md").exists());
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(run_dir.join("state.json")).unwrap())
                .unwrap();
        assert!(
            saved["questions"]
                .as_array()
                .is_none_or(|q| q.iter().all(|q| q["id"] != "named-issue")),
            "{saved}"
        );
        // The brief does not point at an issue file that cannot exist.
        let brief = started["dispatch"]["brief"].as_str().unwrap();
        assert!(
            brief.contains(&format!(
                "Eval: issue {label} was not read. Plan from the request alone; never fetch the issue."
            )),
            "{brief}"
        );
        assert!(!brief.contains("issue.md"), "{brief}");
    }
}

/// A repository, a signed eval config and its key, for the signer-file tests.
fn signed_config(name: &str) -> (Scratch, PathBuf, Scratch) {
    let repo = support::scratch_repo(name);
    let (_, path, eval) = config(&repo, json!({"schema":"adlc.eval/1"}));
    let key = path.parent().unwrap().join("eval_key");
    generate_key(&key);
    std::fs::write(
        &path,
        json!({"schema":"adlc.eval/1","signing":{"key":key}}).to_string(),
    )
    .unwrap();
    (repo, path, eval)
}

fn signers_files(pid: u32) -> Vec<PathBuf> {
    let prefix = format!("adlc-eval-signers-{pid}-");
    // scratch: allow: the test reads the folder where production writes signer files.
    std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| e.path())
        .collect()
}

#[cfg(unix)]
#[test]
fn start_removes_only_stale_signer_files() {
    if adlc_conformance::test_env::skip_without_ssh_keygen("start_removes_only_stale_signer_files")
    {
        return;
    }
    let (repo, path, _eval) = signed_config("eval-stale-signers");
    let mut gone = Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let dead = gone.id();
    // scratch: allow: the test plants synthetic files where production writes, and removes them itself.
    let dir = std::env::temp_dir();
    let stale = dir.join(format!("adlc-eval-signers-{dead}-1-0"));
    let live = dir.join(format!("adlc-eval-signers-{}-1-9", std::process::id()));
    let other_name = dir.join(format!("adlc-eval-signers-{dead}-1-0-extra"));
    let target = dir.join(format!("adlc-eval-signers-target-{dead}"));
    let link = dir.join(format!("adlc-eval-signers-{dead}-2-0"));
    for file in [&stale, &live, &other_name, &target] {
        std::fs::write(file, "synthetic").unwrap();
    }
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let mode = EvalMode::load(&repo, &path).unwrap();
    let kept = [&live, &other_name, &target].map(|f| f.exists());
    let link_kept = link.symlink_metadata().is_ok();
    for file in [&stale, &live, &other_name, &target, &link] {
        let _ = std::fs::remove_file(file);
    }
    drop(mode);
    assert!(!stale.exists(), "a file with a dead pid must go");
    assert_eq!(kept, [true; 3], "live pid, other name and target stay");
    assert!(link_kept, "a symlink stays");
}

#[test]
fn killed_serve_leaves_no_signer_file_after_the_next_start() {
    if adlc_conformance::test_env::skip_without_ssh_keygen(
        "killed_serve_leaves_no_signer_file_after_the_next_start",
    ) {
        return;
    }
    let (repo, path, _eval) = signed_config("eval-kill-signers");
    let mut child = support::command()
        .current_dir(&repo)
        .env("ADLC_NEXT_EVAL", &path)
        .arg("serve")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let start = std::time::Instant::now();
    while signers_files(pid).is_empty() {
        assert!(start.elapsed().as_secs() < 30, "serve wrote no signer file");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!signers_files(pid).is_empty(), "a kill leaves the file");
    let mode = EvalMode::load(&repo, &path).unwrap();
    let left = signers_files(pid);
    drop(mode);
    assert!(left.is_empty(), "the next start must remove {left:?}");
}
