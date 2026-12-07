use crate::support;

use serde_json::{Value, json};
use std::io::Write;
use std::process::Stdio;
use support::model::{Call, Model};

fn invoke_chat(repo: &std::path::Path, request: Value) -> Value {
    let mut child = support::command()
        .current_dir(repo)
        .env(
            "ADLC_NEXT_SETTINGS",
            repo.join(".git/personal/settings.json"),
        )
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}

fn chat_request(model: &Model, mut request: Value) -> Value {
    request["nonces"] = json!(model.nonces());
    invoke_chat(&model.repo, request)
}

fn chat_from(model: &Model, session: &str, input: &Value, answer: &str) -> Value {
    chat_request(
        model,
        json!({"session":session,"tool":"question","input":input,"answers":[[answer]]}),
    )
}

fn chat(model: &Model, input: &Value, answer: &str) -> Value {
    chat_from(model, "s-1", input, answer)
}

fn page_from(model: &Model, session: &str, input: &Value, button: &str) -> Value {
    chat_request(
        model,
        json!({"session":session,"tool":"openchamber_render","input":input,"data":{"button":button}}),
    )
}

fn page(model: &Model, input: &Value, button: &str) -> Value {
    page_from(model, "s-1", input, button)
}

fn current(model: &Model, run: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(format!(".git/adlc-next/runs/{run}/state.json")),
        )
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn blocked_resume_needs_the_owner_to_confirm_the_current_page() {
    let mut model = Model::new("owner-confirm-resume").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let refused = model.one(Call::send_with(
        "start",
        json!({"session":"s-2","request":"Fix an unrelated view"}),
    ));
    assert_eq!(refused["refusal"]["code"], "run-open", "{refused}");
    let prompt = model.one(Call::send_with("confirm", json!({"session":"s-2","kind":"resume-run","params":{"run":run},"reason":"Resume the existing work"})));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let form = chat_from(
        &model,
        "s-2",
        &prompt["confirmPrompt"]["args"],
        "Yes, resume this run",
    );
    assert!(
        form["text"]
            .as_str()
            .unwrap()
            .contains("Nothing was confirmed"),
        "{form}"
    );
    let other = page_from(
        &model,
        "s-3",
        &prompt["confirmPage"],
        "Yes, resume this run",
    );
    assert_eq!(other["ok"], false, "{other}");
    let refused = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(
        refused["refusal"]["code"], "resume-confirmation-required",
        "{refused}"
    );
    let accepted = page_from(
        &model,
        "s-2",
        &prompt["confirmPage"],
        "Yes, resume this run",
    );
    assert_eq!(accepted["ok"], true, "{accepted}");
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(next["ok"], true, "{next}");
    assert_eq!(next["run"], run, "{next}");
    assert_eq!(current(&model, &run)["session"], "s-2");
    let replay = page_from(
        &model,
        "s-2",
        &prompt["confirmPage"],
        "Yes, resume this run",
    );
    assert_eq!(replay["ok"], false, "{replay}");
}

#[test]
fn blocked_resume_rejects_a_stale_page_and_keeps_the_block() {
    let mut model = Model::new("owner-confirm-resume-stale").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2","request":"Fix a chart"}),
    ));
    let request =
        json!({"session":"s-2","kind":"resume-run","params":{"run":run},"reason":"Resume"});
    let prompt = model.one(Call::send_with("confirm", request.clone()));
    let turn = model.one(Call::send_with("turn-ended", json!({"session":"s-1"})));
    assert!(turn["nudge"].is_string(), "{turn}");
    let stale = page_from(
        &model,
        "s-2",
        &prompt["confirmPage"],
        "Yes, resume this run",
    );
    assert_eq!(stale["refusal"]["code"], "confirmation-stale", "{stale}");
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(
        next["refusal"]["code"], "resume-confirmation-required",
        "{next}"
    );
    let fresh = model.one(Call::send_with("confirm", request));
    let declined = page_from(&model, "s-2", &fresh["confirmPage"], "Do not resume");
    assert_eq!(
        declined["refusal"]["code"], "confirmation-cancelled",
        "{declined}"
    );
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(
        next["refusal"]["code"], "resume-confirmation-required",
        "{next}"
    );
}

#[test]
fn resume_log_failure_keeps_the_session_blocked() {
    let mut model = Model::new("owner-confirm-resume-log-failure").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2","request":"Fix a chart"}),
    ));
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"s-2","kind":"resume-run","params":{"run":run},"reason":"Resume"}),
    ));
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let log = dir.join("log.jsonl");
    let saved = dir.join("saved-log");
    std::fs::rename(&log, &saved).unwrap();
    std::fs::create_dir(&log).unwrap();
    let result = page_from(
        &model,
        "s-2",
        &prompt["confirmPage"],
        "Yes, resume this run",
    );
    assert_eq!(result["ok"], false, "{result}");
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&saved, &log).unwrap();
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(
        next["refusal"]["code"], "resume-confirmation-required",
        "{next}"
    );
}

#[test]
fn confirming_one_blocked_sibling_allows_its_resume() {
    let mut model = Model::new("owner-confirm-resume-siblings").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    for session in ["child-a", "child-b"] {
        model.one(Call::send_with(
            "tool-before",
            json!({"session":session,"parentSession":"other-root","tool":"read","args":{}}),
        ));
        let refused = model.one(Call::send_with(
            "start",
            json!({"session":session,"request":"Fix a chart"}),
        ));
        assert_eq!(refused["refusal"]["code"], "run-open", "{refused}");
    }
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"child-a","kind":"resume-run","params":{"run":run},"reason":"Resume"}),
    ));
    let confirmed = page_from(
        &model,
        "other-root",
        &prompt["confirmPage"],
        "Yes, resume this run",
    );
    assert_eq!(confirmed["ok"], true, "{confirmed}");
    let next = model.one(Call::send_with("next", json!({"session":"child-a"})));
    assert_eq!(next["ok"], true, "{next}");
    let blocked = model.one(Call::send_with("next", json!({"session":"child-b"})));
    assert_eq!(
        blocked["refusal"]["code"], "resume-confirmation-required",
        "{blocked}"
    );
    let linked = model.one(Call::send_with(
        "tool-before",
        json!({"session":"child-c","parentSession":"other-root","tool":"read","args":{}}),
    ));
    assert_eq!(linked["decision"], "allow", "{linked}");
    let sibling = model.one(Call::send_with("next", json!({"session":"child-c"})));
    assert_eq!(
        sibling["refusal"]["code"], "resume-confirmation-required",
        "{sibling}"
    );
    let other_guard = model.one(Call::send_with(
        "tool-before",
        json!({"session":"child-b","parentSession":"other-root","tool":"write","args":{"filePath":"src/new.txt","content":"note"}}),
    ));
    // The blocked sibling is not in the run's tree, so the run open in this
    // worktree denies its write without applying its step rules.
    assert_eq!(other_guard["decision"], "deny", "{other_guard}");
    assert!(
        other_guard["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("outside its session tree"),
        "{other_guard}"
    );
    let holder_guard = model.one(Call::send_with(
        "tool-before",
        json!({"session":"s-1","tool":"write","args":{"filePath":"src/new.txt","content":"note"}}),
    ));
    assert_eq!(holder_guard["decision"], "deny", "{holder_guard}");
}

#[test]
fn a_new_conflicting_start_revokes_an_earlier_resume_confirmation() {
    let mut model = Model::new("owner-confirm-resume-revoked").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let conflict = json!({"session":"s-2","request":"Fix a chart"});
    model.one(Call::send_with("start", conflict.clone()));
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"s-2","kind":"resume-run","params":{"run":run},"reason":"Resume"}),
    ));
    let accepted = page_from(
        &model,
        "s-2",
        &prompt["confirmPage"],
        "Yes, resume this run",
    );
    assert_eq!(accepted["ok"], true, "{accepted}");
    let refused = model.one(Call::send_with("start", conflict));
    assert_eq!(refused["refusal"]["code"], "run-open", "{refused}");
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(
        next["refusal"]["code"], "resume-confirmation-required",
        "{next}"
    );
}

#[test]
fn a_new_conflicting_start_invalidates_an_unanswered_resume_page() {
    let mut model = Model::new("owner-confirm-resume-new-conflict").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let conflict = json!({"session":"s-2","request":"Fix a chart"});
    model.one(Call::send_with("start", conflict.clone()));
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"s-2","kind":"resume-run","params":{"run":run},"reason":"Resume"}),
    ));
    let refused = model.one(Call::send_with("start", conflict));
    assert_eq!(refused["refusal"]["code"], "run-open", "{refused}");
    let stale = page_from(
        &model,
        "s-2",
        &prompt["confirmPage"],
        "Yes, resume this run",
    );
    assert_eq!(stale["refusal"]["code"], "confirmation-stale", "{stale}");
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(
        next["refusal"]["code"], "resume-confirmation-required",
        "{next}"
    );
}

#[test]
fn resume_confirmation_is_stale_when_session_ancestry_changes() {
    let mut model = Model::new("owner-confirm-resume-ancestry").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2","request":"Fix a chart"}),
    ));
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"s-2","kind":"resume-run","params":{"run":run},"reason":"Resume"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let recorded = model.one(Call::send_with(
        "tool-before",
        json!({"session":"s-2","parentSession":"new-parent","tool":"read","args":{}}),
    ));
    assert_eq!(recorded["decision"], "allow", "{recorded}");
    let stale = page_from(
        &model,
        "new-parent",
        &prompt["confirmPage"],
        "Yes, resume this run",
    );
    assert_eq!(stale["refusal"]["code"], "confirmation-stale", "{stale}");
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(
        next["refusal"]["code"], "resume-confirmation-required",
        "{next}"
    );
}

#[test]
fn relayed_owner_words_stop_the_pending_run() {
    let mut model = Model::new("owner-confirm-relayed-stop").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(reply["status"], "stopped", "{reply}");
    assert_eq!(current(&model, &run)["status"], "stopped");
    let log = model.log(&run);
    let entry = log
        .iter()
        .find(|entry| entry["request"]["op"] == "stop")
        .unwrap();
    assert_eq!(entry["request"]["source"], "agent-relayed");
    assert_eq!(entry["request"]["words"], "stop it");
}

#[test]
fn relay_requires_a_current_matching_request_and_eligible_session() {
    let mut model = Model::new("owner-confirm-relayed-checks").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let conflicting = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","run":format!("T-{}", "0".repeat(26)),"params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(
        conflicting["refusal"]["code"], "bad-request",
        "{conflicting}"
    );
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    for args in [
        json!({"kind":"stop","reply":" "}),
        json!({"kind":"archive","reply":"yes"}),
        json!({"kind":"setting","reply":"yes"}),
        json!({"session":"other","kind":"stop","reply":"yes"}),
        json!({"kind":"stop","reply":"yes","params":{"run":"invalid"}}),
        json!({"kind":"stop","reply":"yes","run":format!("T-{}", "0".repeat(26)),"params":{"run":run}}),
    ] {
        let reply = model.one(Call::send_with("confirm", args));
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(current(&model, &run)["status"], "open");
    }
    let accepted = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(accepted["status"], "stopped", "{accepted}");
    let replay = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(replay["ok"], false, "{replay}");
}

#[test]
fn relay_uses_the_same_eligible_sessions_as_a_page() {
    let mut model = Model::new("owner-confirm-relayed-holder").with_personal_settings();
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{}}),
    ));
    let started = model.one(Call::send_with(
        "start",
        json!({"session":"child","request":"Add a note"}),
    ));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"session":"child","kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(reply["status"], "stopped", "{reply}");
}

#[test]
fn relay_ignores_ineligible_pending_requests() {
    let mut model = Model::new("owner-confirm-relayed-matches").with_personal_settings();
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{}}),
    ));
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"grandchild","parentSession":"child","tool":"read","args":{}}),
    ));
    let started = model.one(Call::send_with(
        "start",
        json!({"session":"grandchild","request":"Add a note"}),
    ));
    let run = started["run"].as_str().unwrap().to_owned();
    for session in ["child", "grandchild"] {
        let prompt = model.one(Call::send_with(
            "confirm",
            json!({"session":session,"kind":"stop","params":{"run":run},"reason":"Restart"}),
        ));
        assert_eq!(prompt["ok"], true, "{prompt}");
    }
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"session":"child","kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(reply["status"], "stopped", "{reply}");
}

#[test]
fn expired_matching_request_does_not_hide_a_live_relay() {
    let mut model = Model::new("owner-confirm-relayed-expired-match").with_personal_settings();
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{}}),
    ));
    let started = model.one(Call::send_with(
        "start",
        json!({"session":"child","request":"Add a note"}),
    ));
    let run = started["run"].as_str().unwrap().to_owned();
    for session in ["s-1", "child"] {
        let prompt = model.one(Call::send_with(
            "confirm",
            json!({"session":session,"kind":"stop","params":{"run":run},"reason":"Restart"}),
        ));
        assert_eq!(prompt["ok"], true, "{prompt}");
    }
    let path = model.repo.join(".git/adlc-next/confirmations/732d31.json");
    let mut old: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    old["time"] = json!(0);
    std::fs::write(path, old.to_string()).unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(reply["status"], "stopped", "{reply}");
}

#[test]
fn superseded_matching_request_does_not_hide_a_live_relay() {
    let mut model = Model::new("owner-confirm-relayed-superseded-match").with_personal_settings();
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{}}),
    ));
    let started = model.one(Call::send_with(
        "start",
        json!({"session":"child","request":"Add a note"}),
    ));
    let run = started["run"].as_str().unwrap().to_owned();
    for session in ["s-1", "child"] {
        let prompt = model.one(Call::send_with(
            "confirm",
            json!({"session":session,"kind":"stop","params":{"run":run},"reason":"Restart"}),
        ));
        assert_eq!(prompt["ok"], true, "{prompt}");
    }
    let folder = model.repo.join(".git/adlc-next/confirmations");
    let pending: Value =
        serde_json::from_slice(&std::fs::read(folder.join("6368696c64.json")).unwrap()).unwrap();
    std::fs::write(
        folder.join("6368696c64.json.generation"),
        (pending["generation"].as_u64().unwrap() + 1).to_string(),
    )
    .unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(reply["status"], "stopped", "{reply}");
}

#[test]
fn stale_archive_candidate_does_not_hide_a_live_relay() {
    let mut model =
        Model::new("owner-confirm-relayed-stale-archive-match").with_personal_settings();
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{}}),
    ));
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let stop = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Stop"}),
    ));
    assert_eq!(stop["ok"], true, "{stop}");
    let stopped = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let folder = model.repo.join(".git/adlc-next/confirmations");
    let mut stale: Value =
        serde_json::from_slice(&std::fs::read(folder.join("732d31.json")).unwrap()).unwrap();
    stale["session"] = json!("child");
    stale["run"] = json!(format!("T-{}", "0".repeat(26)));
    std::fs::write(folder.join("6368696c64.json"), stale.to_string()).unwrap();
    let archived = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","reply":"archive it"}),
    ));
    assert_eq!(archived["ok"], true, "{archived}");
    assert!(
        model
            .repo
            .join(format!(".git/adlc-next/archive/{run}/state/state.json"))
            .exists()
    );
}

#[test]
fn relay_scrubs_and_caps_words_and_archive_records_them_after_the_move() {
    let mut model = Model::new("owner-confirm-relayed-archive").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let stopped = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let secret = ["gh", "p", "_", &"x".repeat(36)].concat();
    let words = format!("Archive {secret} {}", "å".repeat(400));
    let archived = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","reply":words}),
    ));
    assert_eq!(archived["ok"], true, "{archived}");
    let path = model
        .repo
        .join(format!(".git/adlc-next/archive/{run}/state/log.jsonl"));
    let log = std::fs::read_to_string(path).unwrap();
    assert!(!log.contains(&secret));
    let entry = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|entry| entry["request"]["kind"] == "archive")
        .unwrap();
    assert_eq!(entry["request"]["source"], "agent-relayed");
    let saved = entry["request"]["words"].as_str().unwrap();
    assert_eq!(saved.chars().count(), 300);
    assert!(saved.ends_with('…'));
    assert!(
        !model
            .repo
            .join(format!(".git/adlc-next/runs/{run}"))
            .exists()
    );
}

#[test]
fn relay_reports_an_archive_log_failure_without_hiding_the_move() {
    let mut model = Model::new("owner-confirm-relayed-archive-log").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let stop = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(stop["ok"], true, "{stop}");
    let stopped = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::rename(dir.join("log.jsonl"), dir.join("saved-log")).unwrap();
    std::fs::create_dir(dir.join("log.jsonl")).unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","reply":"archive it"}),
    ));
    assert_eq!(reply["refusal"]["code"], "archive-log", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("was archived")
    );
    assert!(
        model
            .repo
            .join(format!(".git/adlc-next/archive/{run}/state/state.json"))
            .exists()
    );
    assert!(!dir.exists());
}

#[cfg(unix)]
#[test]
fn relayed_archive_never_appends_to_a_linked_log() {
    let mut model = Model::new("owner-confirm-relayed-archive-link").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let stopped = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let outside = model.repo.join("outside-log");
    std::fs::write(&outside, "untouched").unwrap();
    std::fs::remove_file(dir.join("log.jsonl")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("log.jsonl")).unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","reply":"archive it"}),
    ));
    assert_eq!(reply["refusal"]["code"], "archive-log", "{reply}");
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "untouched");
}

#[cfg(unix)]
#[test]
fn relayed_archive_never_appends_to_a_hard_linked_log() {
    let mut model = Model::new("owner-confirm-relayed-archive-hard-link").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let stopped = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let outside = model.repo.join("outside-log");
    std::fs::write(&outside, "untouched").unwrap();
    std::fs::remove_file(dir.join("log.jsonl")).unwrap();
    std::fs::hard_link(&outside, dir.join("log.jsonl")).unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","reply":"archive it"}),
    ));
    assert_eq!(reply["refusal"]["code"], "archive-log", "{reply}");
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "untouched");
}

#[cfg(windows)]
#[test]
fn relayed_archive_replaces_a_hard_linked_log_without_changing_its_target() {
    let mut model = Model::new("owner-confirm-relayed-archive-hard-link").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let stopped = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let outside = model.repo.join("outside-log");
    let original = "{\"event\":\"synthetic\"}\n";
    std::fs::write(&outside, original).unwrap();
    std::fs::remove_file(dir.join("log.jsonl")).unwrap();
    std::fs::hard_link(&outside, dir.join("log.jsonl")).unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","reply":"archive it"}),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(std::fs::read_to_string(outside).unwrap(), original);
    let log = std::fs::read_to_string(
        model
            .repo
            .join(format!(".git/adlc-next/archive/{run}/state/log.jsonl")),
    )
    .unwrap();
    let records: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records[1]["request"]["words"], "archive it");
}

#[test]
fn relay_rechecks_ancestry_away_and_run_snapshot() {
    let mut model = Model::new("owner-confirm-relayed-stale").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{}}),
    ));
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"child","kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let child = model.one(Call::send_with(
        "confirm",
        json!({"session":"child","kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(child["ok"], false, "{child}");
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"5m"}}"#,
    )]);
    let away = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(away["refusal"]["code"], "confirmation-away", "{away}");
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"off"}}"#,
    )]);
    let state_path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state = current(&model, &run);
    state["request"] = json!("A different request");
    std::fs::write(state_path, state.to_string()).unwrap();
    let stale = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(stale["refusal"]["code"], "confirmation-stale", "{stale}");
    assert_eq!(current(&model, &run)["status"], "open");
}

#[test]
fn relayed_stop_reports_when_state_was_saved_but_log_failed() {
    let mut model = Model::new("owner-confirm-relayed-stop-log").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::rename(dir.join("log.jsonl"), dir.join("saved-log")).unwrap();
    std::fs::create_dir(dir.join("log.jsonl")).unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    assert_eq!(reply["refusal"]["code"], "confirmation-log", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("run is stopped")
    );
    assert_eq!(current(&model, &run)["status"], "stopped");
}

#[test]
fn relay_and_click_compete_for_the_same_confirmation() {
    let mut model = Model::new("owner-confirm-relayed-race").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    let mut child = support::command()
        .current_dir(&model.repo)
        .env(
            "ADLC_NEXT_SETTINGS",
            model.repo.join(".git/personal/settings.json"),
        )
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(json!({"session":"s-1","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, stop this run"},"nonces":[prompt["forward"]]}).to_string().as_bytes()).unwrap();
    let relay = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","reply":"stop it"}),
    ));
    let click: Value = serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap();
    assert_eq!(
        [relay["status"] == "stopped", click["status"] == "stopped"]
            .into_iter()
            .filter(|v| *v)
            .count(),
        1,
        "{relay} {click}"
    );
    assert_eq!(
        model
            .log(&run)
            .iter()
            .filter(|entry| entry["request"]["op"] == "stop")
            .count(),
        1
    );
}

#[test]
fn requesting_stop_only_returns_a_confirmation_prompt() {
    let mut model = Model::new("owner-confirm-stop").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({
            "kind":"stop", "params":{"run":run}, "reason":"Restart the work"
        }),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["confirmPrompt"]["tool"], "question", "{reply}");
    assert_eq!(
        reply["confirmPrompt"]["args"]["questions"][0]["header"], "Owner confirmation",
        "{reply}"
    );
    let state = model.one(Call::send_with("status", json!({"run":run})));
    assert_ne!(state["status"], "stopped", "{state}");
}

#[test]
fn stop_requires_exact_option_once_and_rejects_older_prompts() {
    let mut model = Model::new("owner-confirm-label").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let request = json!({"kind":"stop","params":{"run":run},"reason":"Restart the work"});
    let old = model.one(Call::send_with("confirm", request.clone()));
    let fresh = model.one(Call::send_with("confirm", request));
    assert_eq!(fresh["ok"], true, "{fresh}");
    let input = &fresh["confirmPrompt"]["args"];
    assert_ne!(old["confirmPrompt"]["args"], *input);
    let old_page = chat_request(
        &model,
        json!({"session":"s-1","tool":"openchamber_render","input":old["confirmPage"],"data":{"button":"Yes, stop this run"}}),
    );
    assert_eq!(old_page["ok"], false, "{old_page}");
    assert_eq!(current(&model, &run)["status"], "open");
    for (form, answer) in [
        (&old["confirmPrompt"]["args"], "Yes, stop this run"),
        (input, "stop the run"),
        (input, "Yes, stop this run."),
        (input, " Yes, stop this run"),
        (input, "1"),
        (input, "D1 1"),
    ] {
        chat(&model, form, answer);
        assert_eq!(current(&model, &run)["status"], "open", "{answer}");
    }
    let exact_form = chat(&model, input, "Yes, stop this run");
    assert!(
        exact_form["text"]
            .as_str()
            .is_some_and(|text| text.contains("Nothing was confirmed")),
        "{exact_form}"
    );
    assert_eq!(current(&model, &run)["status"], "open");
    let current_page = &fresh["confirmPage"];
    for answer in [
        "stop the run",
        "Yes, stop this run.",
        " Yes, stop this run",
        "1",
        "D1 1",
    ] {
        let refused = page(&model, current_page, answer);
        assert_eq!(refused["ok"], false, "{answer}: {refused}");
        assert_eq!(current(&model, &run)["status"], "open");
    }
    let approved = page(&model, current_page, "Yes, stop this run");
    assert_eq!(approved["ok"], true, "{approved}");
    assert!(approved["sessions"].is_array(), "{approved}");
    assert!(approved["notice"].is_string(), "{approved}");
    assert_eq!(current(&model, &run)["status"], "stopped");
    let log_before = model.log(&run);
    assert!(
        log_before
            .iter()
            .any(|entry| entry["request"]["op"] == "stop" && entry["request"]["source"] == "chat")
    );
    let replay = page(&model, current_page, "Yes, stop this run");
    assert_eq!(replay["ok"], false, "{replay}");
    assert_eq!(model.log(&run), log_before);
}

#[test]
fn page_and_form_mismatches_never_stop_the_run() {
    let mut model = Model::new("owner-confirm-page").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    let page = &prompt["confirmPage"];
    let form = &prompt["confirmPrompt"]["args"];
    let mut edited = page.clone();
    edited["parameters"]["title"] = json!("Different");
    for request in [
        json!({"session":"s-1","tool":"openchamber_render","input":edited,"data":{"button":"Yes, stop this run"}}),
        json!({"session":"s-1","tool":"openchamber_render","input":page,"data":{"button":"Yes, stop this run","note":"Extra"}}),
        json!({"session":"s-1","tool":"question","input":form,"answers":[["Yes, stop this run","Keep the run going"]]}),
        json!({"session":"s-1","tool":"question","input":form,"answers":[["Yes, stop this run"],["Yes, stop this run"]]}),
        json!({"session":"s-1","tool":"openchamber_render","input":form,"answers":[["Yes, stop this run"]]}),
        json!({"session":"s-1","tool":"question","input":page,"data":{"button":"Yes, stop this run"}}),
        json!({"session":"s-1","input":form,"answers":[["Yes, stop this run"]]}),
        json!({"session":"s-1","input":page,"data":{"button":"Yes, stop this run"}}),
    ] {
        chat_request(&model, request);
        assert_eq!(current(&model, &run)["status"], "open");
    }
    let answer = chat_request(
        &model,
        json!({"session":"s-1","tool":"openchamber_render","input":page,"data":{"button":"Yes, stop this run"}}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(current(&model, &run)["status"], "stopped");
}

#[test]
fn archive_refuses_unreadable_state_even_from_a_root_session() {
    let mut model = Model::new("owner-confirm-archive").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let request = json!({"kind":"archive","params":{"run":run},"reason":"Repair state"});
    assert_eq!(
        model.one(Call::send_with("confirm", request.clone()))["ok"],
        false
    );
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{"path":"README.md"}}),
    ));
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::write(dir.join("state.json"), "{").unwrap();
    let mut child_request = request.clone();
    child_request["session"] = json!("child");
    assert_eq!(
        model.one(Call::send_with("confirm", child_request))["ok"],
        false
    );
    let refusal = model.one(Call::send_with("confirm", request));
    assert_eq!(refusal["refusal"]["code"], "state-unreadable", "{refusal}");
    assert!(
        refusal["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("move"),
        "{refusal}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("state.json")).unwrap(),
        "{"
    );
    assert!(
        !model
            .repo
            .join(format!(".git/adlc-next/archive/{run}"))
            .exists()
    );
}

#[test]
fn unreadable_archive_refuses_an_unrecorded_child_that_supplies_its_parent() {
    let mut model = Model::new("owner-confirm-archive-child").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let source = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::write(source.join("state.json"), "{").unwrap();
    let reply = model.one(Call::send_with("confirm", json!({"session":"child","parentSession":"s-1","kind":"archive","params":{"run":run},"reason":"Repair"})));
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(source.is_dir());
}

#[test]
fn archive_never_overwrites_an_existing_target() {
    let mut model = Model::new("owner-confirm-archive-existing").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let source = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let path = source.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["status"] = json!("stopped");
    std::fs::write(path, state.to_string()).unwrap();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Repair"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let target = model.repo.join(format!(".git/adlc-next/archive/{run}"));
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("keep"), "existing").unwrap();
    let reply = page(&model, &prompt["confirmPage"], "Yes, archive this run");
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(source.is_dir());
    assert_eq!(
        std::fs::read_to_string(target.join("keep")).unwrap(),
        "existing"
    );
}

#[test]
fn child_request_requires_a_strict_ancestor() {
    let mut model = Model::new("owner-confirm-ancestry").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{"path":"README.md"}}),
    ));
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"child","kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let input = &prompt["confirmPage"];
    model.one(Call::send_with("tool-before", json!({"session":"sibling","parentSession":"s-1","tool":"read","args":{"path":"README.md"}})));
    for session in ["child", "sibling", "other"] {
        let denied = page_from(&model, session, input, "Yes, stop this run");
        assert_eq!(denied["ok"], false, "{session}: {denied}");
        assert_eq!(current(&model, &run)["status"], "open", "{session}");
    }
    let accepted = page_from(&model, "s-1", input, "Yes, stop this run");
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(current(&model, &run)["status"], "stopped");
}

#[cfg(unix)]
#[test]
fn symlinked_session_directory_cannot_authorize_a_confirmation() {
    let mut model = Model::new("owner-confirm-sessions-symlink").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let linked = model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{"path":"README.md"}}),
    ));
    assert_eq!(linked["decision"], "allow", "{linked}");
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"child","kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let sessions = model.repo.join(".git/adlc-next/sessions");
    let actual = model.repo.join(".git/adlc-next/sessions-real");
    std::fs::rename(&sessions, &actual).unwrap();
    std::os::unix::fs::symlink(&actual, &sessions).unwrap();
    let repo = adlc_core::git::discover(&model.repo).unwrap();
    assert!(adlc_core::state::is_self_or_ancestor(
        &repo.common_dir,
        "child",
        "s-1"
    ));
    let reply = page_from(&model, "s-1", &prompt["confirmPage"], "Yes, stop this run");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(current(&model, &run)["status"], "open");
    assert!(
        model
            .repo
            .join(".git/adlc-next/confirmations/6368696c64.json")
            .exists()
    );
}

#[test]
fn cyclic_session_ancestry_cannot_confirm() {
    let mut model = Model::new("owner-confirm-cycle").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{"path":"README.md"}}),
    ));
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"session":"child","kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let repo = adlc_core::git::discover(&model.repo).unwrap();
    adlc_core::state::record_parent(&repo.common_dir, "s-1", "child").unwrap();
    let reply = page_from(&model, "s-1", &prompt["confirmPage"], "Yes, stop this run");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(current(&model, &run)["status"], "open");
}

#[test]
fn child_setting_confirmation_requires_its_ancestor() {
    let mut model = Model::new("owner-confirm-setting-child").with_personal_settings();
    model.one(Call::send_with("tool-before", json!({"session":"sibling","parentSession":"s-1","tool":"read","args":{"path":"README.md"}})));
    let request = json!({"session":"child","parentSession":"s-1","kind":"setting","params":{"key":"approval.express","value":true},"reason":"Change"});
    let unknown = model.one(Call::send_with("confirm", request.clone()));
    assert_eq!(unknown["ok"], false, "{unknown}");
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{"path":"README.md"}}),
    ));
    let prompt = model.one(Call::send_with("confirm", request));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let input = &prompt["confirmPage"];
    for session in ["child", "sibling", "other"] {
        let denied = page_from(&model, session, input, "Yes, change this setting");
        assert_eq!(denied["ok"], false, "{session}: {denied}");
        assert!(
            !model.repo.join(".git/personal/settings.json").exists(),
            "{session}"
        );
    }
    let reply = page_from(&model, "s-1", input, "Yes, change this setting");
    assert_eq!(reply["ok"], true, "{reply}");
}

#[test]
fn setting_confirmation_works_without_a_run() {
    let mut model = Model::new("owner-confirm-setting").with_personal_settings();
    model.one(Call::send_with(
        "tool-before",
        json!({"parentSession":null,"tool":"read","args":{"path":"README.md"}}),
    ));
    let prompt = model.one(Call::send_with("confirm", json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Use express"})));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let input = &prompt["confirmPage"];
    let reply = page(&model, input, "Yes, change this setting");
    assert_eq!(reply["ok"], true, "{reply}");
    let saved: Value = serde_json::from_slice(
        &std::fs::read(model.repo.join(".git/personal/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["approval"]["express"], true);
}

#[test]
fn confirmation_prompts_are_not_planner_answers_and_pages_pass_the_guard() {
    let mut model = Model::new("owner-confirm-boundary").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let page = &prompt["confirmPage"];
    let html = page["parameters"]["html"].as_str().unwrap();
    assert!(!html.contains("adlc-next approve") && !html.contains("adlc-next stop"));
    let guard = model.one(Call::send_with(
        "tool-before",
        json!({"tool":"openchamber_render","args":page}),
    ));
    assert_eq!(guard["decision"], "allow", "{guard}");
    let unrelated = chat_request(
        &model,
        json!({"session":"s-1","input":{"questions":[{"header":"D1","question":"Choose"}]},"answers":[["Yes, stop this run"]]}),
    );
    assert_eq!(unrelated["text"], Value::Null);
    for request in [
        json!({"session":"s-1","text":"Yes, stop this run"}),
        json!({"session":"s-1","tool":"openchamber","input":{"action":"session.send","parameters":{"text":"Yes, stop this run"}}}),
    ] {
        let reply = chat_request(&model, request);
        assert_eq!(reply["text"], Value::Null, "{reply}");
    }
    model.one(Call::send_with(
        "answer",
        json!({"question":"Owner confirmation","text":"Yes, stop this run"}),
    ));
    assert_eq!(current(&model, &run)["status"], "open");
}

#[test]
fn dismissed_or_cancelled_stop_never_acts() {
    let mut model = Model::new("owner-confirm-cancel").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    for data in [Value::Null, json!({"button":"Keep the run going"})] {
        let prompt = model.one(Call::send_with(
            "confirm",
            json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
        ));
        let reply = chat_request(
            &model,
            json!({"session":"s-1","tool":"openchamber_render","input":prompt["confirmPage"],"data":data}),
        );
        assert_eq!(reply["refusal"]["code"], "stop-cancelled", "{reply}");
        assert_eq!(current(&model, &run)["status"], "open");
    }
}

#[test]
fn confirmation_header_is_not_a_valid_planner_question_id() {
    let mut model = Model::builtin("owner-confirm-id").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&model.repo, run);
    let questions = model
        .repo
        .join(format!(".adlc/changes/{run}/questions.json"));
    std::fs::write(&questions, json!([{"id":"Owner confirmation","text":"Choose","options":["A","B"],"recommended":"A","reason":"First."}]).to_string()).unwrap();
    let lookup = adlc_ticket::program::Lookup::from_env(&model.repo);
    let plan = adlc_ticket::plan::check_plan(&model.repo, run, &lookup)
        .unwrap_or_else(|problems| panic!("{problems:?}"));
    assert!(adlc_ticket::plan::questions(&plan).is_err());
}

#[test]
fn simultaneous_confirmations_act_at_most_once() {
    let mut model = Model::new("owner-confirm-race").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    let request = json!({"session":"s-1","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, stop this run"},"nonces":model.nonces()});
    let repo = &model.repo;
    let (first, second) = std::thread::scope(|scope| {
        let a = scope.spawn(|| invoke_chat(repo, request.clone()));
        let b = scope.spawn(|| invoke_chat(repo, request.clone()));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(
        [first["ok"] == true, second["ok"] == true]
            .into_iter()
            .filter(|v| *v)
            .count(),
        1,
        "{first} {second}"
    );
    assert_eq!(current(&model, &run)["status"], "stopped");
}

#[test]
fn changed_setting_invalidates_the_confirmation() {
    let mut model = Model::new("owner-confirm-setting-stale").with_personal_settings();
    model.one(Call::send_with(
        "tool-before",
        json!({"parentSession":null,"tool":"read","args":{"path":"README.md"}}),
    ));
    let prompt = model.one(Call::send_with("confirm", json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Change"})));
    assert_eq!(prompt["ok"], true, "{prompt}");
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"approval":{"express":true}}"#,
    )]);
    let reply = page(&model, &prompt["confirmPage"], "Yes, change this setting");
    assert_eq!(reply["refusal"]["code"], "confirmation-stale", "{reply}");
}

#[test]
fn locked_settings_cannot_be_changed_by_confirmation() {
    let mut model = Model::new("owner-confirm-policy").with_personal_settings();
    std::fs::write(
        model.repo.join(".adlc/config.json"),
        r#"{"policy":".adlc/policy.json"}"#,
    )
    .unwrap();
    std::fs::write(
        model.repo.join(".adlc/policy.json"),
        r#"{"lock":{"approval.express":false}}"#,
    )
    .unwrap();
    model.one(Call::send_with(
        "tool-before",
        json!({"parentSession":null,"tool":"read","args":{"path":"README.md"}}),
    ));
    let prompt = model.one(Call::send_with("confirm", json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Change"})));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let reply = page(&model, &prompt["confirmPage"], "Yes, change this setting");
    assert_eq!(reply["refusal"]["code"], "setting-locked", "{reply}");
    assert!(!model.repo.join(".git/personal/settings.json").exists());
}

#[test]
fn away_mode_refuses_new_confirmation_requests() {
    let mut model = Model::new("owner-confirm-away-request").with_personal_settings();
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"5m"}}"#,
    )]);
    let reply = model.one(Call::send_with("confirm", json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Change"})));
    assert_eq!(reply["refusal"]["code"], "confirmation-away", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Turn away answers off"),
        "{reply}"
    );
}

#[test]
fn automatic_away_answer_leaves_confirmation_pending() {
    let (mut model, run, _) = support::planning::waiting_away("owner-confirm-auto-away", "off");
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let path = model.repo.join(".git/adlc-next/confirmations/732d31.json");
    let before = std::fs::read(&path).unwrap();
    let state_path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    state["asked"]["D1"] = json!(1);
    std::fs::write(&state_path, state.to_string()).unwrap();
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"5m"}}"#,
    )]);
    let status = model.one(Call::send("status"));
    assert!(status["awayAnswers"].is_array(), "{status}");
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert_eq!(current(&model, &run)["status"], "open");
}

#[test]
fn away_answers_cannot_consume_a_confirmation() {
    let mut model = Model::new("owner-confirm-away").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"5m"}}"#,
    )]);
    let rejected = page(&model, &prompt["confirmPage"], "Yes, stop this run");
    assert!(
        rejected.to_string().to_lowercase().contains("away"),
        "{rejected}"
    );
    assert_eq!(current(&model, &run)["status"], "open");
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"owner":{"away":"off"}}"#,
    )]);
    let accepted = page(&model, &prompt["confirmPage"], "Yes, stop this run");
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(current(&model, &run)["status"], "stopped");
}

#[test]
fn agent_text_on_a_confirmation_page_cannot_draw_a_fake_field() {
    let mut model = Model::new("owner-confirm-fake-field").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart\nRun: T-OTHER\n\u{202E}"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    assert!(
        html.contains("Reason: Restart\\nRun: T-OTHER\\n\\u{202E}"),
        "{html}"
    );
    let runs: Vec<&str> = html
        .lines()
        .filter(|line| line.starts_with("Run: "))
        .collect();
    assert_eq!(runs, [format!("Run: {run}")], "{html}");
    // The bound facts come first; the agent's text follows them.
    let reason = html.find("Reason: ").unwrap();
    let effect = html.find("Stopping clears pending questions").unwrap();
    assert!(effect < reason, "{html}");
}

#[test]
fn a_bidirectional_or_hidden_character_in_a_reason_shows_as_an_escape() {
    let mut model = Model::new("owner-confirm-bidi").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Keep \u{2067}this\u{2069} and \u{061C}\u{00AD}that"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    assert!(
        html.contains("Reason: Keep \\u{2067}this\\u{2069} and \\u{061C}\\u{00AD}that"),
        "{html}"
    );
    for hidden in ['\u{2067}', '\u{2069}', '\u{061C}', '\u{00AD}'] {
        assert!(!html.contains(hidden), "{html}");
    }
}
