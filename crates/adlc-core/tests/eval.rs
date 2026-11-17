mod support;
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
fn git_text(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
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

fn config(repo: &Path, value: Value) -> (EvalMode, PathBuf) {
    // A sibling dedicated folder, never inside the clone.
    let folder = repo.with_extension("eval");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let path = folder.join("config.json");
    std::fs::write(&path, value.to_string()).unwrap();
    (EvalMode::load(repo, &path).unwrap(), path)
}
fn engine(repo: &Path, value: Value) -> (Engine, PathBuf) {
    let (mode, path) = config(repo, value);
    (
        Engine::new(repo.into(), steps::stubs()).with_eval(Some(mode)),
        path,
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
    let e = Engine::new(repo.clone(), steps::stubs());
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
    let (e, _) = engine(&repo, json!({"schema":"adlc.eval/1"}));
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
    start(&Engine::new(repo.clone(), steps::stubs()));
    let (e, _) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    assert_eq!(
        ask(&e, "status", json!({}))["refusal"]["code"],
        "eval-mismatch"
    );
}
#[test]
fn real_process_refuses_an_eval_run() {
    let repo = support::scratch_repo("real-eval");
    let (e, _) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    let real = Engine::new(repo, steps::stubs());
    assert_eq!(
        ask(&real, "next", json!({}))["refusal"]["code"],
        "eval-mismatch"
    );
}
#[test]
fn changed_eval_config_refuses_to_resume() {
    let repo = support::scratch_repo("eval-changed");
    let (e, path) = engine(&repo, json!({"schema":"adlc.eval/1"}));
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
    let (mode, _) = config(&repo, json!({"schema":"adlc.eval/1"}));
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
    let (mode, _) = config(
        &repo,
        json!({"schema":"adlc.eval/1","planApproval":{"policy":"stop"}}),
    );
    let e = Engine::new(repo.clone(), adlc_core::planning::table()).with_eval(Some(mode));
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
    let (e, _) = engine(&repo, json!({"schema":"adlc.eval/1"}));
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
        let (e, _) = engine(&repo, json!({"schema":"adlc.eval/1"}));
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
    let (e, _) = engine(&repo, json!({"schema":"adlc.eval/1"}));
    start(&e);
    assert_eq!(
        ask(&e, "answer", json!({"question":"D1","text":"CSV"}))["refusal"]["code"],
        "eval-owner-answers"
    );
}
#[test]
fn answer_cannot_approve_in_eval_mode() {
    let repo = support::scratch_repo("eval-answer-approve");
    let (e, _) = engine(&repo, json!({"schema":"adlc.eval/1"}));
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
    let (_, path) = config(&repo, json!({"schema":"adlc.eval/1"}));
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
fn guard_denies_commands_that_name_the_eval_variable() {
    let repo = support::scratch_repo("eval-guard-var");
    let e = Engine::new(repo, steps::stubs());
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
        }
        let r = ask(
            &e,
            "tool-before",
            json!({"tool":"write","args":{"filePath":"note.txt","content":"ADLC_NEXT_EVAL"}}),
        );
        // File content is not shell text. Stub one is a broad write step.
        assert_ne!(
            r["reason"], "Eval mode is set only by the process that starts the core.",
            "{r}"
        );
    }
}
#[test]
fn guard_denies_reads_and_writes_of_the_eval_folder() {
    let repo = support::scratch_repo("eval-guard-folder");
    let (e, path) = engine(&repo, json!({"schema":"adlc.eval/1"}));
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
        }
    }
}
#[test]
fn settings_and_repository_config_have_no_eval_key() {
    let repo = support::scratch_repo("eval-settings");
    std::fs::create_dir(repo.join(".adlc")).unwrap();
    std::fs::write(repo.join(".adlc/config.json"), r#"{"eval":true}"#).unwrap();
    let e = Engine::new(repo.clone(), steps::stubs());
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
    let (_, path) = config(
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
    let repo = support::scratch_repo("eval-inside").canonicalize().unwrap();
    let file = repo.join("eval.json");
    std::fs::write(&file, r#"{"schema":"adlc.eval/1"}"#).unwrap();
    assert!(EvalMode::load(&repo, &file).is_err());
    let file = repo.join(".git/eval.json");
    std::fs::write(&file, r#"{"schema":"adlc.eval/1"}"#).unwrap();
    assert!(EvalMode::load(&repo, &file).is_err());
    // A file in an ancestor folder is refused too.
    let file = repo.parent().unwrap().join(format!(
        "ancestor-{}.json",
        repo.file_name().unwrap().to_string_lossy()
    ));
    std::fs::write(&file, r#"{"schema":"adlc.eval/1"}"#).unwrap();
    assert!(EvalMode::load(&repo, &file).is_err());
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
#[test]
fn eval_plan_approval_is_signed_as_eval() {
    let repo = support::scratch_repo("eval-plan");
    let (_, path) = config(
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
    let e = Engine::new(repo.clone(), adlc_core::planning::table()).with_eval(Some(mode));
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
            .args(["verify", "--chain", run, "--mode", "enforce"]);
        if allow {
            command.arg("--allow-eval");
        }
        let output = command.output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(if allow { 0 } else { 1 }),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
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
    let e = Engine::new(repo.clone(), steps::stubs());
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
    let repo = support::scratch_repo("eval-key-boundary")
        .canonicalize()
        .unwrap();
    let (_, path) = config(&repo, json!({"schema":"adlc.eval/1"}));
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
        assert!(EvalMode::load(&repo, &path).is_err());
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
