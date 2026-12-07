use crate::support;
use adlc_models::{
    ApiKey, GatewayProvider,
    stub::{Response, Stub},
};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Output;
use support::scratch_repo;

fn run(repo: &Path, args: &[&str], key: Option<&str>, base: Option<&str>) -> Output {
    let mut cmd = support::command();
    cmd.current_dir(repo)
        .args(args)
        .env_remove(ApiKey::ENV)
        .env_remove("ADLC_CURL")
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
fn missing_curl_names_the_install_action() {
    let repo = scratch_repo("provider-missing-curl");
    let stub = Stub::start(vec![]);
    let raw = secret();
    let out = support::command()
        .current_dir(&repo)
        .args(["debug", "provider", "--role", "judge", "ping"])
        .env_remove(ApiKey::ENV)
        .env_remove(GatewayProvider::BASE_ENV)
        .env(ApiKey::ENV, &raw)
        .env(GatewayProvider::BASE_ENV, stub.url())
        .env("ADLC_CURL", repo.join("missing-curl"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let output: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        output["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Install curl, or use the harness route")
    );
    assert!(
        output["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Install curl")
    );
    assert_eq!(
        output["refusal"]["message"],
        "Cannot find curl. Install curl, or use the harness route."
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains(&raw));
    assert!(!String::from_utf8_lossy(&out.stderr).contains(&raw));
    assert!(stub.requests().is_empty());
}

#[test]
#[cfg(unix)]
fn slow_judge_returns_a_retryable_start_refusal() {
    use std::os::unix::fs::PermissionsExt;

    let repo = scratch_repo("provider-start-timeout");
    let curl = repo.join(".git/slow-curl");
    // Simulate the provider deadline without waiting out a real model's limit.
    std::fs::write(&curl, "#!/bin/sh\ncat >/dev/null\nsleep 1\nexit 28\n").unwrap();
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = support::command()
        .current_dir(&repo)
        .args(["start", "Edit README.md"])
        .env("ADLC_NEXT_STEP_TABLE", "signals-fixture")
        .env(ApiKey::ENV, secret())
        .env(GatewayProvider::BASE_ENV, "http://127.0.0.1/v1")
        .env(GatewayProvider::CURL_ENV, curl)
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["refusal"]["code"], "judge-timeout", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("models.roles.judge") && next.contains("60 s"),
        "{next}"
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("timed out")
    );
    assert!(reply["refusal"]["next"].as_str().unwrap().contains("retry"));
    assert_eq!(
        std::fs::read_dir(repo.join(".git/adlc-next/runs"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn debug_spend_failure_recovers_paid_reply() {
    paid_reply_survives_evidence_failure("spend.jsonl");
}

#[test]
fn debug_log_failure_recovers_paid_reply() {
    paid_reply_survives_evidence_failure("log.jsonl");
}

fn paid_reply_survives_evidence_failure(file: &str) {
    let repo = scratch_repo("provider-evidence-failure");
    let started = run(&repo, &["start", "Synthetic change"], None, None);
    assert!(started.status.success());
    let start: Value = serde_json::from_slice(&started.stdout).unwrap();
    let dir = repo
        .join(".git/adlc-next/runs")
        .join(start["run"].as_str().unwrap());
    let path = dir.join(file);
    if path.exists() {
        std::fs::rename(&path, dir.join("start-log.jsonl")).unwrap();
    }
    std::fs::create_dir(&path).unwrap();
    let raw = secret();
    let mut response = completion(json!({"answer":format!("pong {raw}")}));
    response["usage"]["cost"] = json!(0.02);
    response["id"] = json!(format!("generation-{raw}"));
    let stub = Stub::start(vec![Response::json(200, response)]);
    let out = run(
        &repo,
        &["debug", "provider", "--role", "judge", "ping"],
        Some(&raw),
        Some(&stub.url()),
    );
    assert_eq!(out.status.code(), Some(1));
    let output: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(output["refusal"]["audience"], "agent", "{output}");
    if file == "spend.jsonl" {
        let cause = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap_err()
            .to_string();
        assert!(
            output["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(&cause),
            "{output}"
        );
    }
    assert_eq!(
        output["reply"]["answer"],
        json!({"answer":"pong <redacted>"})
    );
    assert_eq!(output["reply"]["usage"]["tokens_in"], 3);
    assert_eq!(output["reply"]["usage"]["tokens_out"], 2);
    assert_eq!(output["reply"]["usage"]["cost_usd"], 0.02);
    assert_eq!(output["reply"]["id"], "generation-<redacted>");
    let next = output["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("writable") && next.contains("Do not repeat"),
        "{next}"
    );
    assert!(!next.to_lowercase().contains("retry"), "{next}");
    for bytes in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains(&raw));
    }
    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].headers["authorization"],
        format!("Bearer {raw}")
    );
    scan(&repo, &raw);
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
fn provider_call_log_matches_engine_shape() {
    let repo = scratch_repo("provider-log-shape");
    let started = run(&repo, &["start", "Synthetic change"], None, None);
    assert!(started.status.success());
    let start: Value = serde_json::from_slice(&started.stdout).unwrap();
    let stub = Stub::start(vec![Response::json(
        200,
        completion(json!({"answer":"pong"})),
    )]);
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let out = run(
        &repo,
        &["debug", "provider", "--role", "judge", "ping"],
        Some(&secret()),
        Some(&stub.url()),
    );
    assert!(out.status.success());
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let path = repo
        .join(".git/adlc-next/runs")
        .join(start["run"].as_str().unwrap())
        .join("log.jsonl");
    let log = std::fs::read_to_string(path).unwrap();
    let entry: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(entry["event"], "provider-call");
    let ts = entry["ts"]
        .as_u64()
        .expect("epoch milliseconds like engine log entries");
    assert!((before..=after).contains(&ts));
    assert_eq!(entry["request"]["packet"], "ping");
    assert_eq!(
        entry["reply"],
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    );
    assert!(entry.get("kind").is_none());
}

#[test]
fn debug_reviewer_applies_family_rule() {
    let repo = scratch_repo("provider-reviewer-family");
    let config = r#"{"models":{"strengths":{"mid":["acme/builder","openai/gpt-4.1"]}}}"#;
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(repo.join(".adlc/config.json"), config).unwrap();
    let stub = Stub::start(vec![Response::json(
        200,
        completion(json!({"answer":"reviewed"})),
    )]);
    let out = run(
        &repo,
        &["debug", "provider", "--role", "reviewer.tests", "ping"],
        Some(&secret()),
        Some(&stub.url()),
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    // Keep the expected gateway id in this fixture, independent of the defaults.
    assert_eq!(body["model"], "openai/gpt-4.1");
    let builder = adlc_models::resolve(
        &adlc_models::ModelsConfig::from_config_json(Some(config)).unwrap(),
        &adlc_models::Role::Builder,
    );
    assert_ne!(
        body["model"].as_str().unwrap().split('/').next().unwrap(),
        builder.family
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    let note = reply["note"].as_str().unwrap();
    assert!(note.contains("openai/gpt-4.1"), "{note}");
    assert!(note.contains(builder.model.as_str()), "{note}");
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
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["refusal"]["audience"], "agent", "{reply}");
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
        .filter(|v: &Value| v["event"] == "provider-call")
        .collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["request"]["packet"], "ping");
    assert!(events[0]["reply"]["answer"].is_object());
    assert!(events[1]["reply"]["refusal"]["message"].is_string());
    assert_eq!(events[1]["reply"]["refusal"]["audience"], "agent");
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
