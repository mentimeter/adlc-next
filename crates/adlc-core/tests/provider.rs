mod support;
use adlc_models::{
    ApiKey, GatewayProvider,
    stub::{Response, Stub},
};
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output};
use support::{BIN, scratch_repo};

fn run(repo: &Path, args: &[&str], key: Option<&str>, base: Option<&str>) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.current_dir(repo)
        .args(args)
        .env_remove(ApiKey::ENV)
        .env_remove(GatewayProvider::BASE_ENV);
    if let Some(key) = key {
        cmd.env(ApiKey::ENV, key);
    }
    if let Some(base) = base {
        cmd.env(GatewayProvider::BASE_ENV, base);
    }
    cmd.output().unwrap()
}

fn secret() -> String {
    format!(
        "{}-{}",
        ["synthetic", "key"].join("-"),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

fn completion(answer: Value) -> Value {
    json!({"model":"acme/small","choices":[{"message":{"content":answer.to_string()}}],"usage":{"prompt_tokens":3,"completion_tokens":2}})
}

#[test]
fn debug_provider_answers_from_stub() {
    let repo = scratch_repo("provider-answer");
    let stub = Stub::start(vec![Response::json(
        200,
        completion(json!({"answer":"pong"})),
    )]);
    let out = run(
        &repo,
        &["debug", "provider", "--role", "judge", "ping"],
        Some(&secret()),
        Some(&stub.url()),
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["answer"], json!({"answer":"pong"}));
    assert_eq!(stub.requests().len(), 1);
}

#[test]
fn debug_provider_without_key_names_the_fix() {
    let repo = scratch_repo("provider-no-key");
    let stub = Stub::start(vec![]);
    for key in [None, Some("  ")] {
        let out = run(
            &repo,
            &["debug", "provider", "--role", "judge", "ping"],
            key,
            Some(&stub.url()),
        );
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stdout).contains(ApiKey::ENV));
    }
    assert!(stub.requests().is_empty());
}

fn scan(path: &Path, key: &str) {
    for item in std::fs::read_dir(path).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            scan(&path, key);
        } else {
            let bytes = std::fs::read(&path).unwrap();
            assert!(
                !bytes.windows(key.len()).any(|w| w == key.as_bytes()),
                "key in {}",
                path.display()
            );
        }
    }
}

#[test]
fn key_never_appears_in_run_log() {
    let repo = scratch_repo("provider-key-scan");
    let raw = secret();
    let started = run(&repo, &["start", "Synthetic change"], None, None);
    assert!(started.status.success());
    let start: Value = serde_json::from_slice(&started.stdout).unwrap();
    let run_id = start["run"].as_str().unwrap();
    let stub = Stub::start(vec![
        Response::json(200, completion(json!({"answer":format!("pong {raw}")}))),
        Response::text(401, format!("Rejected Bearer {raw}")),
    ]);
    for code in [0, 1] {
        let out = run(
            &repo,
            &["debug", "provider", "--role", "judge", "ping"],
            Some(&raw),
            Some(&stub.url()),
        );
        assert_eq!(out.status.code(), Some(code));
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains(&raw));
        }
    }
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].headers["authorization"],
        format!("Bearer {raw}")
    );
    let dir = repo.join(".git/adlc-next/runs").join(run_id);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let events: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|v: &Value| v["kind"] == "provider-call")
        .collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["request"]["packet"], "ping");
    assert!(events[0]["answer"].is_object());
    assert!(events[1]["error"].is_string());
    assert_eq!(
        std::fs::read_to_string(dir.join("spend.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    scan(&repo, &raw);
}

#[test]
fn provider_usage_errors_exit_2() {
    let repo = scratch_repo("provider-usage");
    for args in [
        vec!["debug"],
        vec!["debug", "other"],
        vec!["debug", "provider"],
        vec!["debug", "provider", "--role", "advisor", "ping"],
        vec!["debug", "provider", "--role", "builder", "ping"],
        vec!["debug", "provider", "--role", "judge"],
    ] {
        let out = run(&repo, &args, None, None);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(!out.stderr.is_empty());
    }
}
