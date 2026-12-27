//! Valid planning files, using the same synthetic fixtures as the planning tests.
use serde_json::{Value, json};
use std::path::Path;

pub const SPEC: &str = include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md");
const TICKET: &str = include_str!("../../../adlc-ticket/tests/fixtures/tickets/good/basic.json");

/// The run's folder under `.adlc/changes/`: the one its state records, else the run id.
pub fn folder(repo: &Path, run: &str) -> String {
    std::fs::read(
        repo.join(".git/adlc-next/runs")
            .join(run)
            .join("state.json"),
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    .and_then(|state| state["folder"].as_str().map(str::to_owned))
    .unwrap_or_else(|| run.to_owned())
}

pub fn write_ticket(repo: &Path, run: &str) {
    let mut ticket: Value = serde_json::from_str(TICKET).unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    let dir = repo.join(".adlc/changes").join(folder(repo, run));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
}

pub fn write_plan(repo: &Path, run: &str) {
    write_ticket(repo, run);
    std::fs::write(
        repo.join(".adlc/changes")
            .join(folder(repo, run))
            .join("spec.md"),
        SPEC,
    )
    .unwrap();
}

/// `settings` with the question level `close-calls`, unless they set a level, as text. The
/// owner who asks for more than the default questions answers them at `questions`, before
/// the plan approval.
#[allow(dead_code)]
pub fn asking_first(mut settings: Value) -> String {
    if settings["questions"]["level"].is_null() {
        settings["questions"]["level"] = json!("close-calls");
    }
    settings.to_string()
}

pub fn waiting_away(label: &str, setting: &str) -> (super::model::Model, String, Value) {
    use super::model::{Call, Model};
    let mut model = Model::asking_first(label);
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        asking_first(json!({"owner":{"away":setting}})),
    )]);
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = started["run"].as_str().unwrap().to_string();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    write_plan(&model.repo, &run);
    std::fs::write(model.repo.join(format!(".adlc/changes/{run_folder}/questions.json")),
        json!([{"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Keeps rows portable."}]).to_string()).unwrap();
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    (model, run, reply)
}

/// Existing scenarios that cross planning must commit ADLC's final run
/// fields before their second done. The dedicated commit lifecycle checks the
/// refusal and governed shell commands itself, without this helper.
pub fn commit_after_refusal(repo: &Path, reply: &Value) -> bool {
    if reply["refusal"]["code"] != "uncommitted-changes"
        || !reply["refusal"]["next"]
            .as_str()
            .is_some_and(|next| next.contains("ADLC has updated the run fields"))
    {
        return false;
    }
    let next = reply["refusal"]["next"].as_str().unwrap();
    // The refusal names the paths once in `git add -- <paths> && git commit … -- <paths>`.
    let added = next
        .split("git add -- ")
        .nth(1)
        .unwrap()
        .split('`')
        .next()
        .unwrap();
    let paths: Vec<&str> = added.split(" && ").next().unwrap().split(' ').collect();
    commit_paths(repo, &paths);
    true
}

pub fn commit(repo: &Path, folder: &str) {
    commit_paths(repo, &[folder]);
}

fn commit_paths(repo: &Path, paths: &[&str]) {
    let mut add = vec!["add", "--"];
    add.extend(paths);
    let mut commit = vec!["commit", "-m", "chore(plan): update plan files", "--"];
    commit.extend(paths);
    for args in [add, commit] {
        let output = adlc_conformance::test_env::git()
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
