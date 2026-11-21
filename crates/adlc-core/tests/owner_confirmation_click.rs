mod support;

use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio};
use support::model::{Call, Model};

fn chat(repo: &Path, request: Value) -> Value {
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
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

fn question(repo: &Path, prompt: &Value, label: &str) -> Value {
    chat(
        repo,
        json!({"session":"s-1","tool":"question","input":prompt["confirmPrompt"]["args"],"answers":[[label]]}),
    )
}

fn page(repo: &Path, prompt: &Value, button: &str) -> Value {
    chat(
        repo,
        json!({"session":"s-1","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":button}}),
    )
}

fn state_path(repo: &Path, run: &str) -> std::path::PathBuf {
    repo.join(format!(".git/adlc-next/runs/{run}/state.json"))
}

fn run_status(repo: &Path, run: &str) -> Value {
    serde_json::from_slice::<Value>(&std::fs::read(state_path(repo, run)).unwrap()).unwrap()["status"].clone()
}

fn assert_page_guidance(reply: &Value) {
    let text = reply["text"].as_str().unwrap_or_default().to_lowercase();
    assert!(
        text.contains("nothing")
            && text.contains("confirm")
            && text.contains("page")
            && text.contains("terminal"),
        "{reply}"
    );
}

#[test]
fn exact_question_label_does_not_stop_or_consume_the_pending_page() {
    let mut model = Model::new("confirmation-click-stop").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"stop","params":{"run":run},"reason":"Restart"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let pending = model.repo.join(".git/adlc-next/confirmations/732d31.json");
    let before = std::fs::read(&pending).unwrap();
    let reply = question(&model.repo, &prompt, "Yes, stop this run");
    assert_page_guidance(&reply);
    assert_eq!(run_status(&model.repo, &run), "open");
    assert_eq!(std::fs::read(&pending).unwrap(), before);
    let stopped = page(&model.repo, &prompt, "Yes, stop this run");
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let replay = page(&model.repo, &prompt, "Yes, stop this run");
    assert_eq!(replay["ok"], false, "{replay}");
}

#[test]
fn exact_question_label_does_not_change_settings_or_consume_the_pending_page() {
    let mut model = Model::new("confirmation-click-setting").with_personal_settings();
    let prompt = model.one(Call::send_with("confirm", json!({"kind":"setting","params":{"key":"approval.express","value":true},"reason":"Change"})));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let reply = question(&model.repo, &prompt, "Yes, change this setting");
    assert_page_guidance(&reply);
    assert!(!model.repo.join(".git/personal/settings.json").exists());
    let changed = page(&model.repo, &prompt, "Yes, change this setting");
    assert_eq!(changed["ok"], true, "{changed}");
    let saved: Value = serde_json::from_slice(
        &std::fs::read(model.repo.join(".git/personal/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["approval"]["express"], true);
}

#[test]
fn unreadable_archive_request_refuses_and_keeps_the_folder() {
    let mut model = Model::new("confirmation-archive-unreadable").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let path = state_path(&model.repo, &run);
    std::fs::write(&path, "{").unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Repair"}),
    ));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "state-unreadable", "{reply}");
    assert!(
        reply["refusal"]["next"].as_str().unwrap().contains("move"),
        "{reply}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    assert!(
        !model
            .repo
            .join(format!(".git/adlc-next/archive/{run}"))
            .exists()
    );
}

#[test]
fn missing_archive_state_requires_manual_recovery() {
    let mut model = Model::new("confirmation-archive-missing").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let path = state_path(&model.repo, &run);
    std::fs::remove_file(&path).unwrap();
    let reply = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Repair"}),
    ));
    assert_eq!(reply["refusal"]["code"], "state-unreadable", "{reply}");
    assert!(
        reply["refusal"]["next"].as_str().unwrap().contains("move"),
        "{reply}"
    );
    assert!(
        !model
            .repo
            .join(format!(".git/adlc-next/archive/{run}"))
            .exists()
    );
}

#[test]
fn readable_stopped_archive_requires_page_and_current_ancestry() {
    let mut model = Model::new("confirmation-archive-readable").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let path = state_path(&model.repo, &run);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["status"] = json!("stopped");
    std::fs::write(&path, saved.to_string()).unwrap();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    assert_page_guidance(&question(&model.repo, &prompt, "Yes, archive this run"));
    assert!(path.exists());
    let outsider = chat(
        &model.repo,
        json!({"session":"outsider","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":"Yes, archive this run"}}),
    );
    assert_eq!(outsider["ok"], false, "{outsider}");
    assert!(path.exists());
    let archived = page(&model.repo, &prompt, "Yes, archive this run");
    assert_eq!(archived["ok"], true, "{archived}");
    assert!(!path.exists());
    assert!(
        model
            .repo
            .join(format!(".git/adlc-next/archive/{run}/state/state.json"))
            .exists()
    );
}

#[test]
fn legacy_unreadable_archive_prompt_cannot_move_a_run() {
    let mut model = Model::new("confirmation-archive-legacy").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let path = state_path(&model.repo, &run);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["status"] = json!("stopped");
    std::fs::write(&path, saved.to_string()).unwrap();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let pending_path = model.repo.join(".git/adlc-next/confirmations/732d31.json");
    let mut pending: Value =
        serde_json::from_slice(&std::fs::read(&pending_path).unwrap()).unwrap();
    pending["snapshot"] = Value::Null;
    std::fs::write(&pending_path, pending.to_string()).unwrap();
    std::fs::write(&path, "{").unwrap();
    let reply = page(&model.repo, &prompt, "Yes, archive this run");
    assert_eq!(reply["refusal"]["code"], "state-unreadable", "{reply}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    assert!(
        !model
            .repo
            .join(format!(".git/adlc-next/archive/{run}"))
            .exists()
    );
}

#[test]
fn archive_refuses_if_state_becomes_unreadable_after_the_prompt() {
    let mut model = Model::new("confirmation-archive-race").with_personal_settings();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap().to_owned();
    let path = state_path(&model.repo, &run);
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["status"] = json!("stopped");
    std::fs::write(&path, saved.to_string()).unwrap();
    let prompt = model.one(Call::send_with(
        "confirm",
        json!({"kind":"archive","params":{"run":run},"reason":"Archive"}),
    ));
    assert_eq!(prompt["ok"], true, "{prompt}");
    std::fs::write(&path, "{").unwrap();
    let reply = page(&model.repo, &prompt, "Yes, archive this run");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "state-unreadable", "{reply}");
    assert!(
        reply["refusal"]["next"].as_str().unwrap().contains("move"),
        "{reply}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    assert!(
        !model
            .repo
            .join(format!(".git/adlc-next/archive/{run}"))
            .exists()
    );
}
