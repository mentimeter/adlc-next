use crate::support;

use adlc_core::{engine::Engine, git, state, steps};
use serde_json::{Value, json};
use std::path::Path;

fn git_cmd(repo: &Path, args: &[&str]) {
    let output = adlc_conformance::test_env::git()
        .current_dir(repo)
        .env("HOME", repo)
        .env("GIT_CONFIG_GLOBAL", repo.join("no-global"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn setup() -> (Engine, adlc_conformance::fixture::Scratch, String, String) {
    let repo = support::scratch_repo("relay-approval-log");
    git_cmd(&repo, &["config", "user.name", "Synthetic"]);
    git_cmd(&repo, &["config", "user.email", "a@example.org"]);
    git_cmd(
        &repo,
        &["commit", "--allow-empty", "--no-gpg-sign", "-m", "base"],
    );
    let engine = Engine::new(repo.path.clone(), steps::planning());
    let start =
        engine.handle(&json!({"session":"owner", "op":"start", "request":"Synthetic change"}));
    let run = start["run"].as_str().unwrap().to_owned();
    let folder = repo.join(format!(".adlc/changes/{run}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(repo.join(".adlc/config.json"), r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"},"test":{"command":"npm test"}}"#).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(folder.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        folder.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    let done = || engine.handle(&json!({"session":"owner", "op":"done"}));
    let first = done();
    assert!(
        support::planning::commit_after_refusal(&repo, &first),
        "{first}"
    );
    assert_eq!(done()["step"], "questions");
    let packet = done();
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    let question = packet["questions"][0]["id"].as_str().unwrap().to_owned();
    (engine, repo, run, question)
}

fn run_dir(repo: &Path, run: &str) -> std::path::PathBuf {
    let repo = git::discover(repo).unwrap();
    state::run_dir(&repo.common_dir, run)
}

fn entries(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn success_logs_sanitized_request_and_reply_without_overwriting_state() {
    let (engine, repo, run, question) = setup();
    let dir = run_dir(&repo, &run);
    let secret = ["gh", "p", "_", &"x".repeat(36)].concat();
    let words = format!("Looks good {secret} {}", "z".repeat(500));
    let request = json!({"id":"success-id", "session":"owner", "op":"approve", "question":question,
        "reply":words, "extra":{"nested":[secret]}});
    let reply = engine.handle(&request);
    assert_eq!(reply["ok"], true, "{reply}");
    let log = entries(&dir);
    let event = log
        .iter()
        .find(|entry| entry["event"] == "plan-approved")
        .unwrap();
    let record = log
        .iter()
        .find(|entry| entry["request"]["id"] == "success-id")
        .unwrap();
    assert_eq!(record["request"]["session"], "owner");
    assert_eq!(record["request"]["op"], "approve");
    assert_eq!(record["request"]["reply"], event["words"]);
    assert_eq!(record["reply"], reply);
    assert!(record["request"]["reply"].as_str().unwrap().chars().count() <= 300);
    assert!(
        !std::fs::read_to_string(dir.join("log.jsonl"))
            .unwrap()
            .contains(&secret)
    );
    let saved = state::load(&git::discover(&repo).unwrap().common_dir, &run).unwrap();
    assert!(!saved.questions.iter().any(|q| q.id == question));
    assert!(
        saved
            .answers
            .iter()
            .any(|answer| answer.question == question && answer.text == "approve")
    );
}

#[test]
fn refusals_are_logged_with_sanitized_malformed_input() {
    let (engine, repo, run, question) = setup();
    let dir = run_dir(&repo, &run);
    let secret = ["gh", "p", "_", &"x".repeat(36)].concat();
    let requests = [
        json!({"id":"stale", "session":"owner", "op":"approve", "question":"approval-old", "reply":format!("approve {secret}")}),
        json!({"id":"malformed", "session":"owner", "op":"approve", "question":question, "reply":{"nested":secret}}),
        json!({"id":"unrelated", "session":"other", "op":"approve", "question":question, "reply":"looks good"}),
    ];
    let replies: Vec<_> = requests
        .iter()
        .map(|request| engine.handle(request))
        .collect();
    assert!(
        replies.iter().all(|reply| reply["ok"] == false),
        "{replies:?}"
    );
    let log = entries(&dir);
    for (request, reply) in requests.iter().zip(replies.iter()) {
        let record = log
            .iter()
            .find(|entry| entry["request"]["id"] == request["id"])
            .unwrap();
        assert_eq!(record["request"]["session"], request["session"]);
        assert_eq!(record["reply"], *reply);
    }
    assert!(
        !std::fs::read_to_string(dir.join("log.jsonl"))
            .unwrap()
            .contains(&secret)
    );
    assert!(!log.iter().any(|entry| entry["event"] == "plan-approved"));
}

#[test]
fn failed_log_keeps_the_original_refusal_and_reports_the_log_failure() {
    let (engine, repo, run, question) = setup();
    let dir = run_dir(&repo, &run);
    std::fs::remove_file(dir.join("log.jsonl")).unwrap();
    std::fs::create_dir(dir.join("log.jsonl")).unwrap();
    let reply =
        engine.handle(&json!({"id":"bad", "session":"owner", "op":"approve", "question":question}));
    assert_eq!(reply["refusal"]["code"], "bad-request", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("could not be logged"),
        "{reply}"
    );
}

#[test]
fn failed_approval_log_after_signing_reports_that_approval_was_written() {
    let (engine, repo, run, question) = setup();
    let dir = run_dir(&repo, &run);
    std::fs::remove_file(dir.join("log.jsonl")).unwrap();
    std::fs::create_dir(dir.join("log.jsonl")).unwrap();
    let reply = engine.handle(&json!({"id":"signed", "session":"owner", "op":"approve", "question":question, "reply":"approve"}));
    assert_eq!(reply["refusal"]["code"], "state-io", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Approval was written"),
        "{reply}"
    );
    let saved = state::load(&git::discover(&repo).unwrap().common_dir, &run).unwrap();
    assert!(
        saved
            .answers
            .iter()
            .any(|answer| answer.question == question && answer.text == "approve")
    );
}

#[test]
fn busy_refusal_does_not_wait_again_to_log() {
    let (engine, repo, run, question) = setup();
    let dir = run_dir(&repo, &run);
    let _lock = state::lock(&dir).unwrap();
    let reply = engine.handle(&json!({"id":"busy", "session":"owner", "op":"approve", "question":question, "reply":"approve"}));
    assert_eq!(reply["refusal"]["code"], "run-busy", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("could not be logged"),
        "{reply}"
    );
}
