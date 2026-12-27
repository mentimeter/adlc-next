use super::*;
use crate::{engine::Engine, steps, testutil};

fn fixture() -> (testutil::Scratch, Repo, String) {
    let top = testutil::temp_repo("confirmation-expiry-followup");
    let engine = Engine::new(top.to_path_buf(), steps::stubs());
    let started = engine.handle(&json!({"op":"start","session":"owner","request":"Add a note"}));
    let run = started["run"].as_str().unwrap().to_owned();
    let repo = crate::git::discover(&top).unwrap();
    (top, repo, run)
}

fn ask_stop(repo: &Repo, run: &str) -> Value {
    let reply = testutil::serve_once(
        &Engine::new(repo.top.clone(), steps::stubs()),
        &json!({"op":"confirm","session":"owner","kind":"stop","params":{"run":run},"reason":"Stop"}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    reply
}

fn click(repo: &Repo, prompt: &Value) -> Value {
    chat(
        repo,
        &json!({"session":"owner","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":STOP},"nonces":[prompt["forward"]]}),
    )
}

fn edit_pending(repo: &Repo, edit: impl FnOnce(&mut Value)) -> PathBuf {
    let path = folder(repo).unwrap().join(name("owner"));
    let mut pending: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    edit(&mut pending);
    std::fs::write(&path, pending.to_string()).unwrap();
    path
}

fn ask_setting(repo: &Repo, session: &str) -> Value {
    request(
        repo,
        json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Change"}).as_object().unwrap(),
        session,
    ).unwrap()
}

#[test]
fn full_record_missing_params_stays_pending() {
    let (_scratch, repo, _) = fixture();
    ask_setting(&repo, "owner");
    let path = edit_pending(&repo, |record| {
        record["time"] = json!(0);
        record.as_object_mut().unwrap().remove("params");
    });
    let before = std::fs::read(&path).unwrap();
    assert!(pending(&repo, "owner"));
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn full_record_expired_setting_is_not_pending_and_is_removed_on_request() {
    let (_scratch, repo, _) = fixture();
    ask_setting(&repo, "owner");
    let path = edit_pending(&repo, |record| record["time"] = json!(0));
    assert!(!pending(&repo, "owner"));
    assert!(path.exists());
    ask_setting(&repo, "other");
    assert!(!path.exists());
    assert!(!pending(&repo, "owner"));
}

#[test]
fn full_record_requires_each_field_and_nested_page_and_question_shapes() {
    let (_scratch, repo, _) = fixture();
    ask_setting(&repo, "owner");
    let path = folder(&repo).unwrap().join(name("owner"));
    let valid: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(pending_fields(&valid).is_some());
    for field in [
        "session",
        "generation",
        "kind",
        "params",
        "run",
        "snapshot",
        "planDigest",
        "reviewDigest",
        "question",
        "page",
        "yes",
        "no",
        "time",
    ] {
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(pending_fields(&missing).is_none(), "missing {field}");
        let mut mistyped = valid.clone();
        mistyped[field] = json!(true);
        assert!(pending_fields(&mistyped).is_none(), "mistyped {field}");
    }
    for pointer in [
        "/page/action",
        "/page/parameters",
        "/page/parameters/html",
        "/page/parameters/title",
        "/page/parameters/awaitAnswer",
        "/question/questions",
        "/question/questions/0/header",
        "/question/questions/0/question",
        "/question/questions/0/multiple",
        "/question/questions/0/options",
        "/question/questions/0/options/0/label",
        "/question/questions/0/options/1/description",
    ] {
        let mut mistyped = valid.clone();
        *mistyped.pointer_mut(pointer).unwrap() = Value::Null;
        assert!(pending_fields(&mistyped).is_none(), "mistyped {pointer}");
    }
    for field in ["params", "run", "snapshot", "planDigest", "reviewDigest"] {
        let mut nullable = valid.clone();
        nullable[field] = Value::Null;
        assert!(pending_fields(&nullable).is_some(), "null {field}");
    }
}

#[cfg(unix)]
#[test]
fn followup_swapped_confirmation_folders_do_not_delete_pending() {
    for swap_base in [false, true] {
        let (_scratch, repo, run) = fixture();
        ask_stop(&repo, &run);
        let dir = folder(&repo).unwrap();
        let pending = edit_pending(&repo, |pending| pending["time"] = json!(0));
        std::fs::remove_file(dir.join(generation_name("owner"))).unwrap();
        let base = repo.common_dir.join("adlc-next");
        let backup = repo.common_dir.join("moved-confirmation-folder");
        let dir_for_hook = dir.clone();
        let path_for_hook = pending.clone();
        install_after_temp_create_hook(Box::new(move |temporary| {
            let swap = if swap_base { &base } else { &dir_for_hook };
            std::fs::rename(swap, &backup)?;
            std::fs::create_dir_all(&dir_for_hook)?;
            let old_dir = if swap_base {
                backup.join("confirmations")
            } else {
                backup.clone()
            };
            std::fs::hard_link(
                old_dir.join(path_for_hook.file_name().unwrap()),
                &path_for_hook,
            )?;
            std::fs::hard_link(old_dir.join(temporary.file_name().unwrap()), temporary)?;
            Ok(())
        }));
        let result = request(&repo, json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Change"}).as_object().unwrap(), "other");
        assert!(result.is_err(), "folder swap must refuse: {swap_base}");
        assert!(
            pending.exists(),
            "folder swap removed the pending record: {swap_base}"
        );
    }
}

#[test]
fn followup_exact_ttl_boundary_is_not_expired() {
    let (_scratch, repo, run) = fixture();
    ask_stop(&repo, &run);
    let dir = folder(&repo).unwrap();
    let path = edit_pending(&repo, |pending| pending["time"] = json!(1000));
    let (pending, identity) = read_pending(&path).unwrap();
    let paths = confirmation_paths(&dir).unwrap();
    assert!(
        !expire_pending(
            &dir,
            &path,
            &pending,
            identity,
            &paths,
            1000 + CONFIRMATION_TTL_MS
        )
        .unwrap()
    );
    assert!(path.exists());
    assert!(
        expire_pending(
            &dir,
            &path,
            &pending,
            identity,
            &paths,
            1001 + CONFIRMATION_TTL_MS
        )
        .unwrap()
    );
    assert!(!path.exists());
}

#[test]
fn followup_malformed_old_records_are_not_removed() {
    let (_scratch, repo, run) = fixture();
    ask_stop(&repo, &run);
    let path = folder(&repo).unwrap().join(name("owner"));
    let valid: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let state_path = state::run_dir(&repo.common_dir, &run).join("state.json");
    let state_before = std::fs::read(&state_path).unwrap();
    for field in ["session", "generation", "kind", "page", "yes", "no", "time"] {
        let mut malformed = valid.clone();
        malformed["time"] = json!(0);
        malformed.as_object_mut().unwrap().remove(field);
        assert!(pending_fields(&malformed).is_none(), "{field}");
        std::fs::write(&path, malformed.to_string()).unwrap();
        let original = std::fs::read(&path).unwrap();
        let result = request(&repo, json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Change"}).as_object().unwrap(), "other");
        assert!(result.is_ok(), "{field}: {result:?}");
        assert_eq!(std::fs::read(&path).unwrap(), original, "{field}");
        assert_eq!(std::fs::read(&state_path).unwrap(), state_before, "{field}");
    }
    for value in [json!(0), json!("invalid"), json!(-1)] {
        let mut record = valid.clone();
        record["time"] = json!(0);
        record["generation"] = value.clone();
        assert!(pending_fields(&record).is_none(), "{value}");
        std::fs::write(&path, record.to_string()).unwrap();
        let original = std::fs::read(&path).unwrap();
        let prompt: Value = serde_json::from_slice(&original).unwrap();
        let reply = chat(
            &repo,
            &json!({"session":"owner","tool":"openchamber_render","input":prompt["page"],"data":{"button":STOP}}),
        );
        assert_eq!(
            reply["refusal"]["code"], "confirmation-io",
            "{value}: {reply}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), original, "{value}");
        assert_eq!(
            state::load(&repo.common_dir, &run).unwrap().status,
            RunStatus::Open
        );
    }
}

#[test]
fn followup_matching_missing_invalid_and_future_time_never_acts() {
    let (_scratch, repo, run) = fixture();
    let prompt = ask_stop(&repo, &run);
    let path = folder(&repo).unwrap().join(name("owner"));
    let valid: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for time in [
        None,
        Some(json!("invalid")),
        Some(json!(crate::engine::now_millis() + 360_000)),
    ] {
        let mut record = valid.clone();
        if let Some(value) = &time {
            record["time"] = value.clone();
        } else {
            record.as_object_mut().unwrap().remove("time");
        }
        std::fs::write(&path, record.to_string()).unwrap();
        let future = time.as_ref().is_some_and(Value::is_u64);
        assert_eq!(pending_fields(&record).is_some(), future, "{time:?}");
        assert_eq!(pending(&repo, "owner"), !future, "{time:?}");
        let reply = click(&repo, &prompt);
        let expected = if future {
            "confirmation-expired"
        } else {
            "confirmation-invalid"
        };
        assert_eq!(reply["refusal"]["code"], expected, "{time:?}: {reply}");
        if expected == "confirmation-invalid" {
            assert_eq!(
                reply["refusal"]["message"],
                "This confirmation record is damaged."
            );
            assert_eq!(
                reply["refusal"]["next"],
                "Call confirm again with the appropriate kind: stop, archive, skip-team-review, setting or resume-run."
            );
            assert!(path.exists());
        } else {
            assert!(!path.exists());
        }
        assert_eq!(
            state::load(&repo.common_dir, &run).unwrap().status,
            RunStatus::Open
        );
    }
}

#[test]
fn followup_action_delayed_past_ttl_does_not_run() {
    let (_scratch, repo, run) = fixture();
    let prompt = ask_stop(&repo, &run);
    let now = crate::engine::now_millis();
    edit_pending(&repo, |pending| {
        pending["time"] = json!(now - CONFIRMATION_TTL_MS + 2000)
    });
    let consumed = std::rc::Rc::new(std::cell::Cell::new(false));
    let observed = consumed.clone();
    install_after_consume_hook(Box::new(move || {
        observed.set(true);
        std::thread::sleep(std::time::Duration::from_millis(2200));
    }));
    let reply = click(&repo, &prompt);
    assert!(consumed.get(), "the page must be consumed before the delay");
    assert_eq!(reply["refusal"]["code"], "confirmation-expired", "{reply}");
    assert_eq!(
        state::load(&repo.common_dir, &run).unwrap().status,
        RunStatus::Open
    );
}

#[test]
fn followup_supersession_survives_newer_page_expiry() {
    let (_scratch, repo, run) = fixture();
    let prompt = ask_stop(&repo, &run);
    let other = repo.clone();
    let run_copy = run.clone();
    install_after_consume_hook(Box::new(move || {
        let newer = ask_stop(&other, &run_copy);
        edit_pending(&other, |pending| pending["time"] = json!(0));
        let reply = click(&other, &newer);
        assert_eq!(reply["refusal"]["code"], "confirmation-expired", "{reply}");
    }));
    let reply = click(&repo, &prompt);
    assert_eq!(
        reply["refusal"]["code"], "confirmation-superseded",
        "{reply}"
    );
    assert_eq!(
        state::load(&repo.common_dir, &run).unwrap().status,
        RunStatus::Open
    );
}
