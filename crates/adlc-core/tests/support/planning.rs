//! Valid planning files, using the same synthetic fixtures as the planning tests.
use serde_json::{Value, json};
use std::path::Path;

pub const SPEC: &str = include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md");
const TICKET: &str = include_str!("../../../adlc-ticket/tests/fixtures/tickets/good/basic.json");

pub fn write_ticket(repo: &Path, run: &str) {
    let mut ticket: Value = serde_json::from_str(TICKET).unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    let dir = repo.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
}

pub fn write_plan(repo: &Path, run: &str) {
    write_ticket(repo, run);
    std::fs::write(repo.join(".adlc/changes").join(run).join("spec.md"), SPEC).unwrap();
}

pub fn waiting_away(label: &str, setting: &str) -> (super::model::Model, String, Value) {
    use super::model::{Call, Model};
    let mut model = Model::builtin(label).with_personal_settings();
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        json!({"owner":{"away":setting}}).to_string(),
    )]);
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = started["run"].as_str().unwrap().to_string();
    write_plan(&model.repo, &run);
    std::fs::write(model.repo.join(format!(".adlc/changes/{run}/questions.json")),
        json!([{"id":"D1","text":"Which format?","options":["CSV","TSV"],"recommended":"CSV","reason":"Keeps rows portable."}]).to_string()).unwrap();
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    (model, run, reply)
}

/// Existing scenarios that cross planning must commit the core's final run
/// fields before their second done. The dedicated commit lifecycle checks the
/// refusal and governed shell commands itself, without this helper.
pub fn commit_after_refusal(repo: &Path, reply: &Value) -> bool {
    if reply["refusal"]["code"] != "uncommitted-changes"
        || !reply["refusal"]["next"]
            .as_str()
            .is_some_and(|next| next.contains("the core has updated the run fields"))
    {
        return false;
    }
    let next = reply["refusal"]["next"].as_str().unwrap();
    let folder = next
        .split("git add -- ")
        .nth(1)
        .unwrap()
        .split('`')
        .next()
        .unwrap();
    commit(repo, folder);
    true
}

pub fn commit(repo: &Path, folder: &str) {
    for args in [
        vec!["add", "--", folder],
        vec!["commit", "-m", "Plan files", "--", folder],
    ] {
        let output = std::process::Command::new("git")
            .current_dir(repo)
            .args(&args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
