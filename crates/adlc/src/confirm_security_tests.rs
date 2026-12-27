use super::*;
use crate::{engine::Engine, steps, testutil};

#[test]
fn archive_log_copy_does_not_modify_a_hard_link_target() {
    let top = testutil::temp_repo("archive-log-copy");
    let dir = top.join("run");
    std::fs::create_dir(&dir).unwrap();
    let outside = top.join("outside-log");
    let original = "{\"event\":\"synthetic\"}\n";
    std::fs::write(&outside, original).unwrap();
    std::fs::hard_link(&outside, dir.join("log.jsonl")).unwrap();
    append_archive_log_copy(&dir, &json!({"event":"archive"})).unwrap();
    assert_eq!(std::fs::read_to_string(outside).unwrap(), original);
    let saved = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let entries: Vec<Value> = saved
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        entries,
        vec![json!({"event":"synthetic"}), json!({"event":"archive"})]
    );
}

fn fixture() -> (
    testutil::Scratch,
    Repo,
    String,
    crate::settings::TestSettingsGuard,
) {
    let top = testutil::temp_repo("confirmation-security");
    let settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    let engine = Engine::new(top.to_path_buf(), steps::stubs());
    let started = engine.handle(&json!({"op":"start","session":"owner","request":"Add a note"}));
    let run = started["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"))
        .to_owned();
    report_root(&engine, "owner");
    let repo = crate::git::discover(&top).unwrap();
    (top, repo, run, settings)
}

/// The adapter sends `parentSession: null` on every tool call of a root session.
fn report_root(engine: &Engine, session: &str) {
    let reply = engine.handle(&json!({"op":"tool-before","session":session,"tool":"read","args":{"filePath":"README.md"},"parentSession":null}));
    assert_eq!(reply["ok"], true, "{reply}");
}

fn setting(repo: &Repo) -> Value {
    let list = crate::settings::list(&repo.top).unwrap();
    let current = list["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "approval.express")
        .unwrap()["current"]
        .clone();
    json!({"kind":"setting","params":{"key":"approval.express","value":current},"reason":"Keep the setting"})
}

fn leader_confirmation_vector(kind: &str, run: &str) -> Value {
    let file = "planning/owner-ask.jsonl";
    let id = format!("owner-ask.confirm-{kind}");
    let mut cases = adlc_conformance::vectors::load(file)
        .unwrap()
        .into_iter()
        .filter(|case| case.id() == id);
    let vector = cases.next().expect("missing confirmation vector");
    assert!(cases.next().is_none(), "duplicate confirmation vector");
    adlc_conformance::schema::check_vector(file, &vector.value).unwrap();
    let confirmation = vector.get("confirmation");
    assert_eq!(confirmation["kind"], kind);
    let mut request = vector.get("expect")["options"][0]["leaderCall"].clone();
    assert_eq!(request["action"], "confirm");
    assert_eq!(request["kind"], "remote-run");
    assert_eq!(request["params"]["action"], "confirm");
    assert_eq!(request["params"]["run"], "$run");
    assert_eq!(request["params"]["kind"], "$kind");
    assert_eq!(request["params"]["params"], "$params");
    request["params"]["run"] = json!(run);
    request["params"]["kind"] = confirmation["kind"].clone();
    request["params"]["params"] = confirmation["params"].clone();
    request["op"] = request.as_object_mut().unwrap().remove("action").unwrap();
    request["session"] = json!("leader");
    request
}

fn ask(repo: &Repo, mut value: Value) -> Value {
    value["op"] = json!("confirm");
    value["session"] = json!("owner");
    let reply = testutil::serve_once(&Engine::new(repo.top.clone(), steps::stubs()), &value);
    assert_eq!(reply["ok"], true, "{reply}");
    reply
}

fn click(repo: &Repo, prompt: &Value, button: &str) -> Value {
    chat(
        repo,
        &json!({"session":"owner","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":button},"nonces":[prompt["forward"]]}),
    )
}

fn replace_after_consumption(repo: &Repo) {
    let repo = repo.clone();
    install_after_consume_hook(Box::new(move || {
        std::fs::remove_file(folder(&repo).unwrap().join(generation_name("owner"))).unwrap();
        let newer = ask(&repo, setting(&repo));
        assert_eq!(newer["ok"], true, "{newer}");
    }));
}

fn assert_superseded(reply: &Value) {
    assert_eq!(
        reply["refusal"]["code"], "confirmation-superseded",
        "{reply}"
    );
}

#[test]
fn security_setting_counter_reset_refuses_without_changing_the_setting() {
    let (_scratch, repo, _, _settings) = fixture();
    let before = crate::settings::list(&repo.top).unwrap();
    let prompt = ask(&repo, setting(&repo));
    replace_after_consumption(&repo);
    assert_superseded(&click(&repo, &prompt, CHANGE));
    assert_eq!(crate::settings::list(&repo.top).unwrap(), before);
}

fn prepare_review(repo: &Repo, run: &str) {
    let dir = state::run_dir(&repo.common_dir, run);
    let plan = repo
        .top
        .join(".adlc/changes")
        .join(state::folder_of(&repo.common_dir, run));
    std::fs::create_dir_all(&plan).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(plan.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        plan.join("spec.md"),
        include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    let digest = crate::planning::covered_plan(&repo.top, run)
        .unwrap()
        .hash();
    let mut st = state::load(&repo.common_dir, run).unwrap();
    st.open = 0;
    st.questions = vec![state::Question {
        id: format!("approval-{}", &digest[7..19]),
        text: "Approve?".into(),
        options: vec![],
        recommended: None,
        reason: None,
        ..Default::default()
    }];
    state::save_atomic(&dir, &st).unwrap();
    std::fs::write(
        dir.join("step-table.json"),
        json!({"steps":["plan-approval"]}).to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("plan-review.json"), json!({"schema":"adlc.plan-review/1","digest":digest,"commit":null,"number":null,"url":null,"reviewers":[],"state":"waiting","openedAt":null,"checkedAt":null}).to_string()).unwrap();
}

#[test]
fn security_deleted_counter_at_late_check_refuses() {
    let (_scratch, repo, _, _settings) = fixture();
    let prompt = ask(&repo, setting(&repo));
    let dir = folder(&repo).unwrap();
    install_after_consume_hook(Box::new(move || {
        std::fs::remove_file(dir.join(generation_name("owner"))).unwrap()
    }));
    assert_eq!(click(&repo, &prompt, CHANGE)["ok"], false);
}

#[test]
fn security_missing_counter_recovers_existing_pending_generation() {
    let (_scratch, repo, _, _settings) = fixture();
    ask(&repo, setting(&repo));
    let dir = folder(&repo).unwrap();
    let pending = dir.join(name("owner"));
    let before: Value = serde_json::from_slice(&std::fs::read(&pending).unwrap()).unwrap();
    std::fs::remove_file(dir.join(generation_name("owner"))).unwrap();
    ask(&repo, setting(&repo));
    let after: Value = serde_json::from_slice(&std::fs::read(pending).unwrap()).unwrap();
    assert_eq!(
        after["generation"].as_u64().unwrap(),
        before["generation"].as_u64().unwrap() + 1
    );
}

#[cfg(unix)]
#[test]
fn security_counter_link_is_refused() {
    use std::os::unix::fs::symlink;
    let (_scratch, repo, _, _settings) = fixture();
    let dir = folder(&repo).unwrap();
    let outside = repo.top.join("counter");
    std::fs::write(&outside, "1").unwrap();
    symlink(&outside, dir.join(generation_name("owner"))).unwrap();
    assert!(read_generation(&dir, "owner").is_err());
}

#[cfg(unix)]
#[test]
fn security_pending_link_is_refused() {
    use std::os::unix::fs::symlink;
    let (_scratch, repo, _, _settings) = fixture();
    let prompt = ask(&repo, setting(&repo));
    let pending = folder(&repo).unwrap().join(name("owner"));
    let outside = repo.top.join("pending");
    std::fs::copy(&pending, &outside).unwrap();
    std::fs::remove_file(&pending).unwrap();
    symlink(&outside, &pending).unwrap();
    let reply = click(&repo, &prompt, CHANGE);
    assert_eq!(reply["refusal"]["code"], "confirmation-io", "{reply}");
    assert!(
        std::fs::symlink_metadata(pending)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[cfg(unix)]
#[test]
fn security_counter_tmp_link_is_refused_without_truncation() {
    use std::os::unix::fs::symlink;
    let (_scratch, repo, _, _settings) = fixture();
    let dir = folder(&repo).unwrap();
    let outside = repo.top.join("sentinel");
    std::fs::write(&outside, "unchanged").unwrap();
    symlink(
        &outside,
        dir.join(format!("{}.tmp", generation_name("owner"))),
    )
    .unwrap();
    let result = request(&repo, setting(&repo).as_object().unwrap(), "owner");
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "unchanged");
}

#[test]
fn security_failed_temp_write_is_cleaned_and_request_can_retry() {
    let (_scratch, repo, _, _settings) = fixture();
    let dir = folder(&repo).unwrap();
    let temporary = dir.join(format!("{}.tmp", generation_name("owner")));
    install_after_temp_create_hook(Box::new(|_| {
        Err(std::io::Error::other("synthetic write failure"))
    }));
    let result = request(&repo, setting(&repo).as_object().unwrap(), "owner");
    assert!(result.is_err());
    assert!(
        !temporary.exists(),
        "failed write left its temporary file behind"
    );
    assert_eq!(ask(&repo, setting(&repo))["ok"], true);
}

#[test]
fn security_preexisting_temp_file_is_refused_and_preserved() {
    let (_scratch, repo, _, _settings) = fixture();
    let dir = folder(&repo).unwrap();
    let temporary = dir.join(format!("{}.tmp", generation_name("owner")));
    std::fs::write(&temporary, "unchanged").unwrap();
    let result = request(&repo, setting(&repo).as_object().unwrap(), "owner");
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(temporary).unwrap(), "unchanged");
}

#[cfg(unix)]
#[test]
fn security_failed_temp_write_preserves_replaced_link() {
    use std::os::unix::fs::symlink;
    let (_scratch, repo, _, _settings) = fixture();
    let dir = folder(&repo).unwrap();
    let temporary = dir.join(format!("{}.tmp", generation_name("owner")));
    let outside = repo.top.join("sentinel");
    std::fs::write(&outside, "unchanged").unwrap();
    let target = outside.clone();
    install_after_temp_create_hook(Box::new(move |path| {
        std::fs::remove_file(path).unwrap();
        symlink(&target, path).unwrap();
        Err(std::io::Error::other("synthetic write failure"))
    }));
    let result = request(&repo, setting(&repo).as_object().unwrap(), "owner");
    assert!(result.is_err());
    assert!(
        std::fs::symlink_metadata(temporary)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "unchanged");
}

fn forge_run(repo: &Repo, run: Value) -> Value {
    let path = folder(repo).unwrap().join(name("owner"));
    let mut pending: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    pending["run"] = run;
    std::fs::write(path, pending.to_string()).unwrap();
    pending
}

#[test]
fn pending_run_security_forged_actions_refuse_without_side_effects() {
    let (_scratch, repo, run, _settings) = fixture();
    let dir = state::run_dir(&repo.common_dir, &run);
    let initial_state = std::fs::read(dir.join("state.json")).unwrap();
    for kind in ["stop", "setting", "archive", "skip-team-review"] {
        std::fs::write(dir.join("state.json"), &initial_state).unwrap();
        if kind == "skip-team-review" {
            prepare_review(&repo, &run);
        }
        if kind == "archive" {
            let mut st = state::load(&repo.common_dir, &run).unwrap();
            st.status = RunStatus::Stopped;
            state::save_atomic(&dir, &st).unwrap();
        }
        for invalid in [
            json!("../outside"),
            json!("a/b"),
            json!("not-ticket"),
            json!(42),
        ] {
            let before = std::fs::read(dir.join("state.json")).unwrap();
            let settings_before = crate::settings::list(&repo.top).unwrap();
            let (request, button) = match kind {
                "setting" => (setting(&repo), CHANGE),
                "stop" => (
                    json!({"kind":kind,"params":{"run":run},"reason":"Stop"}),
                    STOP,
                ),
                "skip-team-review" => (
                    json!({"kind":kind,"params":{"run":run},"reason":"Skip"}),
                    SKIP_TEAM,
                ),
                _ => (
                    json!({"kind":kind,"params":{"run":run},"reason":"Archive"}),
                    ARCHIVE,
                ),
            };
            let prompt = ask(&repo, request);
            let fake_dir = invalid
                .as_str()
                .map(|id| state::run_dir(&repo.common_dir, id));
            if let Some(fake_dir) = &fake_dir {
                std::fs::create_dir_all(fake_dir).unwrap();
                std::fs::write(fake_dir.join("state.json"), &before).unwrap();
            }
            let pending = forge_run(&repo, invalid.clone());
            assert!(
                pending_run(&pending).is_err(),
                "{kind}: {invalid} must not name a run"
            );
            assert!(
                !allowed_session(&repo, &pending, "owner"),
                "{kind}: {invalid}"
            );
            let reply = click(&repo, &prompt, button);
            assert_eq!(reply["ok"], false, "{kind}: {invalid}: {reply}");
            assert_eq!(
                reply["refusal"]["code"], "confirmation-io",
                "{kind}: {invalid}: {reply}"
            );
            assert!(
                reply["refusal"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("invalid run"),
                "{kind}: {invalid}: {reply}"
            );
            assert!(
                reply["refusal"]["next"]
                    .as_str()
                    .unwrap()
                    .contains("call confirm with the appropriate kind"),
                "{reply}"
            );
            assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
            assert_eq!(crate::settings::list(&repo.top).unwrap(), settings_before);
            if let Some(fake_dir) = fake_dir {
                assert_eq!(std::fs::read(fake_dir.join("state.json")).unwrap(), before);
                assert!(!fake_dir.join("state.lock").exists(), "{kind}: {invalid}");
                std::fs::remove_dir_all(&fake_dir).unwrap();
                let _ = std::fs::remove_dir(fake_dir.parent().unwrap());
            }
            assert!(!repo.common_dir.join("adlc-next/archive").exists());
        }
    }
}

#[test]
fn pending_run_security_skip_rejects_invalid_before_creating_a_lock() {
    let (_scratch, repo, run, _settings) = fixture();
    let state_path = state::run_dir(&repo.common_dir, &run).join("state.json");
    let before = std::fs::read(&state_path).unwrap();
    for invalid in [
        json!("../outside"),
        json!("a/b"),
        json!("not-ticket"),
        json!(42),
    ] {
        let pending = json!({"session":"owner", "run":invalid});
        assert!(pending_run(&pending).is_err(), "{invalid}");
        let refusal = skip_team_review(&repo, &pending, "owner", None)
            .unwrap_err()
            .to_json();
        assert_eq!(
            refusal["refusal"]["code"], "confirmation-io",
            "{invalid}: {refusal}"
        );
        assert!(
            refusal["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("invalid run"),
            "{invalid}: {refusal}"
        );
        if let Some(id) = invalid.as_str() {
            assert!(!state::run_dir(&repo.common_dir, id).exists(), "{invalid}");
        }
        assert_eq!(std::fs::read(&state_path).unwrap(), before);
    }
}

#[test]
fn pending_run_security_valid_actions_and_runless_setting_still_work() {
    let (_scratch, repo, run, _settings) = fixture();
    let dir = state::run_dir(&repo.common_dir, &run);
    let initial_state = std::fs::read(dir.join("state.json")).unwrap();
    for kind in ["setting", "stop", "skip-team-review"] {
        std::fs::write(dir.join("state.json"), &initial_state).unwrap();
        if kind == "skip-team-review" {
            prepare_review(&repo, &run);
        }
        let (request, button) = match kind {
            "setting" => (setting(&repo), CHANGE),
            "stop" => (
                json!({"kind":kind,"params":{"run":run},"reason":"Stop"}),
                STOP,
            ),
            _ => (
                json!({"kind":kind,"params":{"run":run},"reason":"Skip"}),
                SKIP_TEAM,
            ),
        };
        let prompt = ask(&repo, request);
        let reply = click(&repo, &prompt, button);
        assert_eq!(reply["ok"], true, "{kind}: {reply}");
        if kind == "stop" {
            assert_eq!(
                state::load(&repo.common_dir, &run).unwrap().status,
                RunStatus::Stopped
            );
        } else if kind == "skip-team-review" {
            assert!(
                state::load(&repo.common_dir, &run)
                    .unwrap()
                    .team_review_skip
                    .is_some()
            );
        }
    }
}

fn set_pending_time(repo: &Repo, time: u64) -> std::path::PathBuf {
    let path = folder(repo).unwrap().join(name("owner"));
    let mut pending: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    pending["time"] = json!(time);
    std::fs::write(&path, pending.to_string()).unwrap();
    path
}

#[test]
fn expiry_expired_page_refuses_and_does_not_stop() {
    let (_scratch, repo, run, _settings) = fixture();
    let before = std::fs::read(state::run_dir(&repo.common_dir, &run).join("state.json")).unwrap();
    let prompt = ask(
        &repo,
        json!({"kind":"stop","params":{"run":run},"reason":"Stop"}),
    );
    let path = set_pending_time(&repo, 0);
    let reply = click(&repo, &prompt, STOP);
    assert_eq!(reply["refusal"]["code"], "confirmation-expired", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        "This confirmation expired before it was answered."
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Call confirm again with the appropriate kind: stop, archive, skip-team-review, setting or resume-run."
    );
    assert!(!path.exists());
    assert_eq!(
        std::fs::read(state::run_dir(&repo.common_dir, &run).join("state.json")).unwrap(),
        before
    );

    // A leader's page is bound to that chat and to the child's current link.
    let engine = Engine::new(repo.top.clone(), steps::stubs());
    report_root(&engine, "leader");
    let link = |leader: Value| {
        engine.handle(&json!({
            "op":"tool-before", "session":"owner", "parentSession":null,
            "leaderSession":leader, "tool":"read", "args":{"filePath":"README.md"}
        }))
    };
    assert_eq!(link(json!("leader"))["ok"], true);
    let request = json!({"op":"confirm","session":"leader","kind":"stop","params":{"run":run},"reason":"Stop"});
    let prompt = testutil::serve_once(&engine, &request);
    assert_eq!(prompt["ok"], true, "{prompt}");
    let answer = |session: &str, prompt: &Value| {
        chat(
            &repo,
            &json!({
                "session":session,"tool":"openchamber_render","input":prompt["confirmPage"],
                "data":{"button":STOP},"nonces":[prompt["forward"]]
            }),
        )
    };
    assert_eq!(
        answer("owner", &prompt)["refusal"]["code"],
        "confirmation-session"
    );
    assert_eq!(link(Value::Null)["ok"], true);
    assert_eq!(
        answer("leader", &prompt)["refusal"]["code"],
        "confirmation-session"
    );
    assert_eq!(
        state::load(&repo.common_dir, &run).unwrap().status,
        RunStatus::Open
    );
    assert_eq!(link(json!("leader"))["ok"], true);
    report_root(&engine, "unrelated");
    for (name, session, params, code) in [
        (
            "unrelated",
            "unrelated",
            json!({"run":run,"action":"confirm","kind":"stop","params":{}}),
            "confirmation-session",
        ),
        (
            "recursive",
            "leader",
            json!({"run":run,"action":"confirm","kind":"remote-run","params":{}}),
            "bad-request",
        ),
        (
            "wrong run",
            "leader",
            json!({"run":run,"action":"confirm","kind":"stop","params":{"run":"invalid"}}),
            "bad-request",
        ),
        (
            "unknown field",
            "leader",
            json!({"run":run,"action":"confirm","kind":"stop","params":{},"extra":true}),
            "bad-request",
        ),
    ] {
        let reply = engine.handle(&json!({"op":"confirm","session":session,"kind":"remote-run","params":params,"reason":"Stop"}));
        assert_eq!(reply["refusal"]["code"], code, "{name}: {reply}");
    }
    // A runless kind still binds the leader, run and child worktree.
    let settings = setting(&repo);
    let setting_request = json!({"op":"confirm","session":"leader","kind":"remote-run",
        "params":{"run":run,"action":"confirm","kind":"setting","params":settings["params"]},"reason":"Keep the setting"});
    let setting_prompt = testutil::serve_once(&engine, &setting_request);
    assert_eq!(setting_prompt["ok"], true, "{setting_prompt}");
    let chosen = chat(
        &repo,
        &json!({"session":"leader","tool":"openchamber_render",
        "input":setting_prompt["confirmPage"],"data":{"button":CHANGE},"nonces":[setting_prompt["forward"]]}),
    );
    assert_eq!(chosen["ok"], true, "{chosen}");
    assert!(
        chosen["text"]
            .as_str()
            .unwrap_or_default()
            .contains("continue"),
        "{chosen}"
    );
    let request = json!({"op":"confirm","session":"leader","kind":"remote-run",
        "params":{"run":run,"action":"confirm","kind":"stop","params":{}},"reason":"Stop"});
    let prompt = testutil::serve_once(&engine, &request);
    assert_eq!(prompt["ok"], true, "{prompt}");
    let refused = engine.handle(&json!({"op":"confirm","session":"leader","kind":"remote-run","promptRefused":"A synthetic tool refusal"}));
    assert_eq!(refused["promptRefused"], true, "{refused}");
    assert_eq!(refused["ask"], prompt["ask"], "{refused}");
    assert!(
        !refused["instruction"]
            .as_str()
            .unwrap_or_default()
            .contains("words verbatim"),
        "{refused}"
    );
    let relayed =
        engine.handle(&json!({"op":"confirm","session":"leader","kind":"stop","reply":"yes"}));
    assert_eq!(relayed["refusal"]["code"], "confirmation-kind", "{relayed}");
    assert_eq!(
        answer("owner", &prompt)["refusal"]["code"],
        "confirmation-session"
    );
    assert_eq!(answer("leader", &prompt)["ok"], true);
    assert_eq!(
        state::load(&repo.common_dir, &run).unwrap().status,
        RunStatus::Stopped
    );
    // A stopped run can also be archived through its leader's page.
    let archive = testutil::serve_once(
        &engine,
        &json!({"op":"confirm","session":"leader","kind":"remote-run",
        "params":{"run":run,"action":"confirm","kind":"archive","params":{}},"reason":"Archive"}),
    );
    assert_eq!(archive["ok"], true, "{archive}");
    let archived = chat(
        &repo,
        &json!({"session":"leader","tool":"openchamber_render",
        "input":archive["confirmPage"],"data":{"button":ARCHIVE},"nonces":[archive["forward"]]}),
    );
    assert_eq!(archived["ok"], true, "{archived}");
    assert!(
        repo.common_dir
            .join("adlc-next/archive")
            .join(&run)
            .join("state")
            .is_dir()
    );

    // Exercise the vector's requests and real page clicks in a fresh child run.
    drop(_settings);
    let (_vector_scratch, repo, run, _vector_settings) = fixture();
    let engine = Engine::new(repo.top.clone(), steps::stubs());
    report_root(&engine, "leader");
    let linked = engine.handle(&json!({"op":"tool-before","session":"owner",
        "parentSession":null,"leaderSession":"leader","tool":"read","args":{}}));
    assert_eq!(linked["ok"], true, "{linked}");
    for (kind, button) in [("setting", CHANGE), ("stop", STOP), ("archive", ARCHIVE)] {
        let request = leader_confirmation_vector(kind, &run);
        let prompt = testutil::serve_once(&engine, &request);
        assert_eq!(prompt["ok"], true, "{kind}: {prompt}");
        let denied = chat(
            &repo,
            &json!({"session":"owner","tool":"openchamber_render",
            "input":prompt["confirmPage"],"data":{"button":button},"nonces":[prompt["forward"]]}),
        );
        assert_eq!(denied["ok"], false, "{kind}: {denied}");
        let accepted = chat(
            &repo,
            &json!({"session":"leader","tool":"openchamber_render",
            "input":prompt["confirmPage"],"data":{"button":button},"nonces":[prompt["forward"]]}),
        );
        assert_eq!(accepted["ok"], true, "{kind}: {accepted}");
        if kind != "archive" {
            let saved = state::load(&repo.common_dir, &run).unwrap();
            assert_eq!(saved.session, "owner");
            if kind == "stop" {
                assert_eq!(saved.status, RunStatus::Stopped);
            }
        }
    }
    assert!(
        repo.common_dir
            .join("adlc-next/archive")
            .join(&run)
            .join("state")
            .is_dir()
    );
}

#[test]
fn expiry_many_expired_records_do_not_block_request() {
    let (_scratch, repo, _, _settings) = fixture();
    let dir = folder(&repo).unwrap();
    ask(&repo, setting(&repo));
    let mut pending: Value =
        serde_json::from_slice(&std::fs::read(dir.join(name("owner"))).unwrap()).unwrap();
    pending["time"] = json!(0);
    for i in 0..1025 {
        pending["session"] = json!(format!("old-{i}"));
        std::fs::write(dir.join(format!("old-{i}.json")), pending.to_string()).unwrap();
    }
    let incomplete = dir.join("incomplete.json");
    let incomplete_record = json!({"session":"incomplete","time":0}).to_string();
    std::fs::write(&incomplete, &incomplete_record).unwrap();
    let reply = request(&repo, setting(&repo).as_object().unwrap(), "owner");
    assert!(reply.is_ok(), "{reply:?}");
    assert_eq!(
        std::fs::read_to_string(incomplete).unwrap(),
        incomplete_record
    );
    assert_eq!(
        std::fs::read_dir(&dir)
            .unwrap()
            .filter(|entry| entry
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "json"))
            .count(),
        2
    );
}

#[test]
fn expiry_malformed_records_refuse_and_are_preserved() {
    let (_scratch, repo, run, _settings) = fixture();
    let dir = folder(&repo).unwrap();
    let path = dir.join("malformed.json");
    std::fs::write(&path, "not json").unwrap();
    let error = request(&repo, setting(&repo).as_object().unwrap(), "owner").unwrap_err();
    assert_eq!(error.code, "confirmation-io");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
    std::fs::remove_file(path).unwrap();
    let state_path = state::run_dir(&repo.common_dir, &run).join("state.json");
    let before = std::fs::read(&state_path).unwrap();
    let prompt = ask(
        &repo,
        json!({"kind":"stop","params":{"run":run},"reason":"Stop"}),
    );
    let path = set_pending_time(&repo, 0);
    let mut pending: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    pending["time"] = json!("old");
    let record = pending.to_string();
    std::fs::write(&path, &record).unwrap();
    let reply = click(&repo, &prompt, STOP);
    assert_eq!(reply["refusal"]["code"], "confirmation-invalid", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        "This confirmation record is damaged."
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Call confirm again with the appropriate kind: stop, archive, skip-team-review, setting or resume-run."
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), record);
    assert_eq!(std::fs::read(state_path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn expiry_link_is_refused_and_preserved() {
    use std::os::unix::fs::symlink;
    let (_scratch, repo, _, _settings) = fixture();
    let dir = folder(&repo).unwrap();
    let outside = repo.top.join("outside-pending");
    std::fs::write(&outside, json!({"session":"other","time":0}).to_string()).unwrap();
    let link = dir.join("linked.json");
    symlink(&outside, &link).unwrap();
    let error = request(&repo, setting(&repo).as_object().unwrap(), "owner").unwrap_err();
    assert_eq!(error.code, "confirmation-io");
    assert!(
        std::fs::symlink_metadata(link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(outside.exists());
}

#[cfg(unix)]
#[test]
fn security_linked_adlc_parent_is_refused() {
    use std::os::unix::fs::symlink;
    let top = testutil::temp_repo("confirmation-parent-link");
    let repo = crate::git::discover(&top).unwrap();
    let outside = repo.top.join("outside");
    std::fs::create_dir(&outside).unwrap();
    symlink(&outside, repo.common_dir.join("adlc-next")).unwrap();
    assert!(folder(&repo).is_err());
    assert!(!outside.join("confirmations").exists());
}

/// A newer request that advances the counter and then fails to save its record leaves the
/// older record behind. That record is superseded: it must not count as pending, and it
/// must still refuse to act.
#[test]
fn superseded_record_after_a_failed_request_is_not_pending_and_stays_unusable() {
    let (_scratch, repo, _, _settings) = fixture();
    let before = crate::settings::list(&repo.top).unwrap();
    let prompt = ask(&repo, setting(&repo));
    assert!(
        pending(&repo, "owner"),
        "a fresh request must count as pending"
    );
    let dir = folder(&repo).unwrap();
    let record = std::fs::read(dir.join(name("owner"))).unwrap();
    // The counter write succeeds; the record write that follows it fails.
    install_after_temp_create_hook(Box::new(|_| {
        install_after_temp_create_hook(Box::new(|_| {
            Err(std::io::Error::other("synthetic record write failure"))
        }));
        Ok(())
    }));
    assert!(request(&repo, setting(&repo).as_object().unwrap(), "owner").is_err());
    let counter: u64 =
        serde_json::from_slice(&std::fs::read(dir.join(generation_name("owner"))).unwrap())
            .unwrap();
    let stale: Value = serde_json::from_slice(&record).unwrap();
    assert_eq!(counter, stale["generation"].as_u64().unwrap() + 1);
    assert_eq!(std::fs::read(dir.join(name("owner"))).unwrap(), record);
    assert!(
        !pending(&repo, "owner"),
        "a superseded record must not keep the handover closed"
    );
    assert_superseded(&click(&repo, &prompt, CHANGE));
    assert_eq!(crate::settings::list(&repo.top).unwrap(), before);
}

#[test]
fn pending_record_without_its_counter_still_counts_as_pending() {
    let (_scratch, repo, _, _settings) = fixture();
    ask(&repo, setting(&repo));
    let dir = folder(&repo).unwrap();
    std::fs::remove_file(dir.join(generation_name("owner"))).unwrap();
    assert!(pending(&repo, "owner"));
}

/// While a request holds the confirmations lock it may have saved its counter but not yet
/// its record, so an older record that looks superseded must still count as pending.
#[test]
fn superseded_looking_record_counts_as_pending_while_a_request_holds_the_lock() {
    let (_scratch, repo, _, _settings) = fixture();
    ask(&repo, setting(&repo));
    let dir = folder(&repo).unwrap();
    let record: Value =
        serde_json::from_slice(&std::fs::read(dir.join(name("owner"))).unwrap()).unwrap();
    let newer = record["generation"].as_u64().unwrap() + 1;
    let lock = state::lock(&dir).unwrap();
    save_confirmation(&dir, &generation_name("owner"), &newer).unwrap();
    assert!(
        pending(&repo, "owner"),
        "a request in progress must keep the handover closed"
    );
    // After the lock is released, the record is superseded again. That case is checked by
    // superseded_record_after_a_failed_request_is_not_pending_and_stays_unusable; checking
    // it here would race with parallel tests whose child processes briefly hold the lock.
    drop(lock);
}

#[test]
fn ancestry_unknown_session_cannot_confirm_its_own_runless_request() {
    let (_scratch, repo, _, _settings) = fixture();
    let engine = Engine::new(repo.top.clone(), steps::stubs());
    let mut request = setting(&repo);
    request["op"] = json!("confirm");
    request["session"] = json!("unreported");
    let prompt = testutil::serve_once(&engine, &request);
    assert_eq!(prompt["ok"], true, "{prompt}");
    let before = std::fs::read(repo.top.join("personal-settings.json")).ok();
    let reply = chat(
        &repo,
        &json!({"session":"unreported","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":CHANGE},"nonces":[prompt["forward"]]}),
    );
    assert_ne!(reply["ok"], true, "{reply}");
    assert_eq!(
        std::fs::read(repo.top.join("personal-settings.json")).ok(),
        before
    );
    let pending: Value = serde_json::from_slice(
        &std::fs::read(folder(&repo).unwrap().join(name("unreported"))).unwrap(),
    )
    .unwrap();
    assert!(!allowed_session(&repo, &pending, "unreported"));
    report_root(&engine, "unreported");
    assert!(allowed_session(&repo, &pending, "unreported"));
}

#[test]
fn ancestry_reported_null_does_not_turn_a_child_into_a_root() {
    let (_scratch, repo, _, _settings) = fixture();
    let engine = Engine::new(repo.top.clone(), steps::stubs());
    let reply = engine.handle(&json!({"op":"tool-before","session":"child","tool":"read","args":{"filePath":"README.md"},"parentSession":"owner"}));
    assert_eq!(reply["ok"], true, "{reply}");
    report_root(&engine, "child");
    let pending = json!({"session":"child","kind":"setting"});
    assert!(!allowed_session(&repo, &pending, "child"));
    assert!(allowed_session(&repo, &pending, "owner"));
}
