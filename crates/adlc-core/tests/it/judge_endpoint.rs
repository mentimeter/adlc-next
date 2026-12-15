use crate::fixture as signing_fixture;
use crate::support;

use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn secret(part: &str) -> String {
    ["synthetic", part, &std::process::id().to_string()].join("-")
}

fn completion(model: &str, reason: &str) -> Response {
    let answer = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":reason},
        {"signal":"unclear-request","verdict":"none","reason":"clear"}
    ]});
    Response::json(
        200,
        json!({"model":model,"choices":[{"message":{"content":answer.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
    )
}

fn repo(label: &str) -> adlc_conformance::fixture::Scratch {
    let root = support::scratch_repo(label);
    support::signing::signal_repo(&root);
    std::fs::create_dir_all(root.join(".adlc")).unwrap();
    std::fs::write(
        root.join(".adlc/config.json"),
        r#"{"models":{"strengths":{"cheap":"acme/small"}}}"#,
    )
    .unwrap();
    let out = adlc_conformance::test_env::git()
        .args(["add", "."])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(out.status.success());
    let out = adlc_conformance::test_env::git()
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-qm",
            "Fixture",
        ])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(out.status.success());
    root
}

fn start(
    root: &Path,
    gateway: &Stub,
    endpoint: &Stub,
    gateway_key: &str,
    endpoint_key: &str,
) -> Value {
    start_with_model(
        root,
        gateway,
        endpoint,
        gateway_key,
        endpoint_key,
        Some("acme/endpoint"),
    )
}

fn start_with_model(
    root: &Path,
    gateway: &Stub,
    endpoint: &Stub,
    gateway_key: &str,
    endpoint_key: &str,
    model: Option<&str>,
) -> Value {
    let mut command = support::command();
    command
        .args(["start", "Edit README.md"])
        .current_dir(root)
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("home/config"))
        .env_remove("GH_CONFIG_DIR")
        .env("ADLC_NEXT_SESSION", "endpoint-test")
        .env("ADLC_NEXT_STEP_TABLE", "signals-fixture")
        .env("ADLC_AI_GATEWAY_URL", gateway.url())
        .env("AI_GATEWAY_API_KEY", gateway_key)
        .env("ADLC_JUDGE_URL", endpoint.url())
        .env("ADLC_JUDGE_API_KEY", endpoint_key);
    if let Some(model) = model {
        command.env("ADLC_JUDGE_MODEL", model);
    } else {
        command.env_remove("ADLC_JUDGE_MODEL");
    }
    let out = command.output().unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)))
}

fn evidence(root: &Path, started: &Value) -> String {
    let dir = root.join(format!(
        ".git/adlc-next/runs/{}",
        started["run"].as_str().unwrap()
    ));
    ["log.jsonl", "spend.jsonl", "signals.json"]
        .iter()
        .map(|name| std::fs::read_to_string(dir.join(name)).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn eval_service_digest_tracks_endpoint_url_and_model_without_the_judge_key() {
    const CHILD: &str = "ADLC_TEST_DIGEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let repo = std::env::var_os("ADLC_TEST_DIGEST_REPO").unwrap();
        let config = std::env::var_os("ADLC_TEST_DIGEST_CONFIG").unwrap();
        let mode = adlc_core::eval::EvalMode::load(Path::new(&repo), Path::new(&config)).unwrap();
        println!(
            "digest={}",
            mode.gateway_digest("T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH").unwrap()
        );
        return;
    }
    let root = support::scratch_repo("eval-endpoint-digest");
    let dir = adlc_conformance::target_scratch!("eval-endpoint-config");
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"schema":"adlc.eval/1","questions":{"policy":"owner-model","model":"acme/medium","brief":"Keep output portable."}}"#).unwrap();
    let digest = |url: &str, model: &str, key: &str| {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "judge_endpoint::eval_service_digest_tracks_endpoint_url_and_model_without_the_judge_key",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("ADLC_TEST_DIGEST_REPO", &root)
            .env("ADLC_TEST_DIGEST_CONFIG", &path)
            .env("ADLC_JUDGE_URL", url)
            .env("ADLC_JUDGE_MODEL", model)
            .env("ADLC_JUDGE_API_KEY", key)
            .env_remove("AI_GATEWAY_API_KEY")
            .env_remove("ADLC_AI_GATEWAY_URL")
            .env_remove("ADLC_CURL")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        String::from_utf8(output.stdout)
            .unwrap()
            .split("digest=")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_owned()
    };
    let key = secret("digest-a");
    let first = digest("https://first.example.test/v1", "acme/first", &key);
    assert_ne!(
        first,
        digest("https://second.example.test/v1", "acme/first", &key)
    );
    assert_ne!(
        first,
        digest("https://first.example.test/v1", "acme/second", &key)
    );
    assert_eq!(
        first,
        digest(
            "https://first.example.test/v1",
            "acme/first",
            &secret("digest-b")
        )
    );
}

#[test]
fn endpoint_judge_is_called_without_a_gateway_key_and_scrubs_both_keys() {
    if signing_fixture::isolated(
        "judge_endpoint::endpoint_judge_is_called_without_a_gateway_key_and_scrubs_both_keys",
    ) {
        return;
    }
    let root = repo("judge-endpoint-success");
    let endpoint_key = secret("endpoint");
    let endpoint = Stub::start(vec![Response::json(
        200,
        json!({
            "id": endpoint_key,
            "model": format!("acme/endpoint-{endpoint_key}"),
            "provider": endpoint_key,
            "answers": {"s0":{"type":"noul","noul":0.7},"s1":{"type":"noul","noul":0.19}},
            "usage": {"input_tokens":17,"output_tokens":3}
        }),
    )]);
    let gateway = Stub::start(vec![]);
    let started = start(&root, &gateway, &endpoint, "", &endpoint_key);
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(endpoint.requests().len(), 1);
    assert!(endpoint.catalogue_requests().is_empty());
    assert!(gateway.requests().is_empty());
    let saved = evidence(&root, &started);
    assert!(
        saved.contains("acme/endpoint") && saved.contains("\"source\":\"jev\""),
        "{saved}"
    );
    assert!(saved.contains("127.0.0.1"), "{saved}");
    assert!(saved.contains("<redacted>"), "{saved}");
    assert!(!saved.contains(&endpoint_key), "{saved}");
}

#[test]
fn endpoint_defaults_to_the_preferred_model() {
    if signing_fixture::isolated("judge_endpoint::endpoint_defaults_to_the_preferred_model") {
        return;
    }
    let root = repo("judge-endpoint-default");
    let endpoint = Stub::start(vec![system_one_reply(
        json!({"s0":{"type":"noul","noul":0.7},"s1":{"type":"noul","noul":0.19}}),
        None,
    )]);
    let gateway = Stub::start(vec![]);
    let started = start_with_model(&root, &gateway, &endpoint, "", &secret("endpoint"), None);
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(endpoint.requests().len(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(&endpoint.requests()[0].body).unwrap()["model"],
        "jev-latest"
    );
}

#[test]
fn unusable_endpoint_reply_falls_back_once() {
    if signing_fixture::isolated("judge_endpoint::unusable_endpoint_reply_falls_back_once") {
        return;
    }
    let root = repo("judge-endpoint-unusable");
    let endpoint = Stub::start(vec![Response::json(
        200,
        json!({"model":"acme/endpoint","answers":{},"usage":{"input_tokens":1,"output_tokens":1}}),
    )]);
    let gateway = Stub::start(vec![completion("acme/small", "fallback")]);
    let started = start(
        &root,
        &gateway,
        &endpoint,
        &secret("gateway"),
        &secret("endpoint"),
    );
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(endpoint.requests().len(), 1);
    assert_eq!(gateway.requests().len(), 1);
    let saved = evidence(&root, &started);
    assert!(
        saved.contains("unusable reply") && saved.contains("acme/small"),
        "{saved}"
    );
    let spend = std::fs::read_to_string(root.join(format!(
        ".git/adlc-next/runs/{}/spend.jsonl",
        started["run"].as_str().unwrap()
    )))
    .unwrap();
    assert_eq!(spend.lines().count(), 2);
}

#[test]
fn pinned_judge_ignores_the_endpoint() {
    if signing_fixture::isolated("judge_endpoint::pinned_judge_ignores_the_endpoint") {
        return;
    }
    let root = repo("judge-endpoint-pinned");
    std::fs::write(
        root.join(".adlc/config.json"),
        r#"{"models":{"roles":{"judge":"acme/pinned"}}}"#,
    )
    .unwrap();
    assert!(
        adlc_conformance::test_env::git()
            .args(["add", ".adlc/config.json"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        adlc_conformance::test_env::git()
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Pin judge"
            ])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    let endpoint = Stub::start(vec![completion("acme/endpoint", "unused")]);
    let gateway = Stub::start(vec![completion("acme/pinned", "synthetic")]);
    let started = start(
        &root,
        &gateway,
        &endpoint,
        &secret("gateway"),
        &secret("endpoint"),
    );
    assert_eq!(started["ok"], true, "{started}");
    assert!(endpoint.requests().is_empty());
    assert_eq!(gateway.requests().len(), 1);
    let saved = evidence(&root, &started);
    assert!(
        saved.contains("acme/pinned") && saved.contains("\"source\":\"pinned\""),
        "{saved}"
    );
}

#[test]
fn fallback_scrubs_overlapping_gateway_and_endpoint_keys() {
    if signing_fixture::isolated(
        "judge_endpoint::fallback_scrubs_overlapping_gateway_and_endpoint_keys",
    ) {
        return;
    }
    let root = repo("judge-overlapping-keys");
    let gateway_key = secret("gateway");
    let marker = ["private", "suffix", &std::process::id().to_string()].join("-");
    let endpoint_key = format!("{gateway_key}-{marker}");
    let endpoint = Stub::start(vec![Response::text(500, "unavailable".into())]);
    let answer = json!({"verdicts":[{"signal":"behavior-change","verdict":"add","reason":endpoint_key},{"signal":"unclear-request","verdict":"none","reason":"clear"}]});
    let gateway = Stub::start(vec![Response::json(
        200,
        json!({"model":"acme/small","choices":[{"message":{"content":answer.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
    )]);
    let started = start(&root, &gateway, &endpoint, &gateway_key, &endpoint_key);
    assert_eq!(started["ok"], true, "{started}");
    let saved = evidence(&root, &started);
    assert!(!saved.contains(&marker), "{saved}");
}

#[test]
fn endpoint_failure_falls_back_to_gateway_and_scrubs_both_keys() {
    if signing_fixture::isolated(
        "judge_endpoint::endpoint_failure_falls_back_to_gateway_and_scrubs_both_keys",
    ) {
        return;
    }
    let root = repo("judge-endpoint-failure");
    let endpoint_key = secret("endpoint");
    let gateway_key = secret("gateway");
    let endpoint = Stub::start(vec![Response::text(
        500,
        format!("failure {endpoint_key} {gateway_key}"),
    )]);
    let gateway = Stub::start(vec![completion(
        "acme/small",
        &format!("{endpoint_key} {gateway_key}"),
    )]);
    let started = start(&root, &gateway, &endpoint, &gateway_key, &endpoint_key);
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(endpoint.requests().len(), 1);
    assert_eq!(gateway.requests().len(), 1);
    let saved = evidence(&root, &started);
    assert!(
        saved.contains("acme/small") && saved.contains("\"source\":\"fallback\""),
        "{saved}"
    );
    assert!(saved.contains("127.0.0.1"), "{saved}");
    assert!(
        !saved.contains(&endpoint_key) && !saved.contains(&gateway_key),
        "{saved}"
    );
    let dir = root.join(format!(
        ".git/adlc-next/runs/{}",
        started["run"].as_str().unwrap()
    ));
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let event = log
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["event"] == "model-fallback")
        .unwrap();
    let reason = event["reason"].as_str().unwrap();
    assert!(
        reason.contains("ADLC_JUDGE_URL") && reason.contains("ADLC_JUDGE_API_KEY"),
        "{reason}"
    );
    assert!(!reason.contains("AI_GATEWAY_API_KEY"), "{reason}");
}

fn system_one_reply(answers: Value, cost: Option<f64>) -> Response {
    let mut usage = json!({"input_tokens": 17, "output_tokens": 3});
    if let Some(cost) = cost {
        usage["cost"] = json!(cost);
    }
    Response::json(
        200,
        json!({"id":"fixture-id","model":"acme/endpoint","provider":"fixture","answers":answers,"usage":usage}),
    )
}

#[test]
fn system_one_sends_nouls_to_normalized_path() {
    if signing_fixture::isolated("judge_endpoint::system_one_sends_nouls_to_normalized_path") {
        return;
    }
    let root = repo("system-one-request");
    let key = secret("endpoint");
    let endpoint = Stub::start(vec![system_one_reply(
        json!({
            "s0":{"type":"noul","noul":0.7},
            "s1":{"type":"noul","noul":0.19}
        }),
        Some(0.012),
    )]);
    let gateway = Stub::start(vec![]);
    let started = start(&root, &gateway, &endpoint, "", &key);
    assert_eq!(started["ok"], true, "{started}");
    let requests = endpoint.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/systemone");
    assert_eq!(
        requests[0].headers.get("authorization"),
        Some(&format!("Bearer {key}"))
    );
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "acme/endpoint");
    let state: Value = serde_json::from_str(body["state"].as_str().unwrap()).unwrap();
    assert!(state.get("undecided").is_none());
    assert!(state.get("request").is_some());
    assert!(state.get("files").is_some());
    assert_eq!(state["truncated"], false);
    let questions = body["questions"].as_object().unwrap();
    assert_eq!(questions.len(), 2);
    for name in ["s0", "s1"] {
        assert_eq!(questions[name]["type"], "noul");
        assert!(!questions[name]["instructions"].as_str().unwrap().is_empty());
    }
    assert!(gateway.requests().is_empty());
    let saved = evidence(&root, &started);
    assert!(saved.contains("0.012"), "{saved}");
    assert!(!saved.contains(&key), "{saved}");
}

#[test]
fn system_one_invalid_answers_fall_back_once_and_keep_spend() {
    if signing_fixture::isolated(
        "judge_endpoint::system_one_invalid_answers_fall_back_once_and_keep_spend",
    ) {
        return;
    }
    for (index, answers) in [
        json!({"s0":{"type":"score","noul":0.4},"s1":{"type":"noul","noul":0.4}}),
        json!({"s0":{"type":"noul","noul":0.4}}),
        json!({"s0":{"type":"noul","noul":1.5},"s1":{"type":"noul","noul":0.4}}),
        json!({"s0":{"type":"noul","noul":"0.4"},"s1":{"type":"noul","noul":0.4}}),
        json!({"s0":{"type":"noul","noul":0.4},"s1":{"type":"noul","noul":0.4},"extra":{"type":"noul","noul":0.4}}),
    ].into_iter().enumerate() {
        let root = repo(&format!("system-one-invalid-{index}"));
        let endpoint = Stub::start(vec![system_one_reply(answers, None)]);
        let gateway = Stub::start(vec![completion("acme/small", "fallback")]);
        let started = start(&root, &gateway, &endpoint, &secret("gateway"), &secret("endpoint"));
        assert_eq!(started["ok"], true, "{started}");
        assert_eq!(endpoint.requests().len(), 1);
        assert_eq!(gateway.requests().len(), 1);
        let spend = std::fs::read_to_string(root.join(format!(".git/adlc-next/runs/{}/spend.jsonl", started["run"].as_str().unwrap()))).unwrap();
        let entries: Vec<Value> = spend.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["tokens_in"], 17);
        assert_eq!(entries[0]["tokens_out"], 3);
        assert!(entries[0]["cost_usd"].is_null());
    }
}

#[test]
fn system_one_probability_threshold_edges() {
    if signing_fixture::isolated("judge_endpoint::system_one_probability_threshold_edges") {
        return;
    }
    for (index, probability, included, verdict) in [
        (0, 0.19, false, "none"),
        (1, 0.20, true, "unsure"),
        (2, 0.69, true, "unsure"),
        (3, 0.70, true, "add"),
    ] {
        let root = repo(&format!("system-one-edge-{index}"));
        let endpoint = Stub::start(vec![system_one_reply(
            json!({
                "s0":{"type":"noul","noul":probability},
                "s1":{"type":"noul","noul":0.19}
            }),
            None,
        )]);
        let gateway = Stub::start(vec![]);
        let started = start(&root, &gateway, &endpoint, "", &secret("endpoint"));
        assert_eq!(started["ok"], true, "{started}");
        assert_eq!(endpoint.requests()[0].path, "/v1/systemone");
        let saved = evidence(&root, &started);
        let reason = format!("judge: judge endpoint p={probability:.2} ({verdict})");
        assert_eq!(saved.contains(&reason), included, "{saved}");
        assert!(gateway.requests().is_empty());
    }
}

#[test]
fn system_one_large_state_skips_endpoint_and_calls_gateway() {
    if signing_fixture::isolated(
        "judge_endpoint::system_one_large_state_skips_endpoint_and_calls_gateway",
    ) {
        return;
    }
    let root = repo("system-one-large-state");
    let endpoint = Stub::start(vec![]);
    let gateway = Stub::start(vec![completion("acme/small", "fallback")]);
    let out = support::command()
        .args(["start", &"x".repeat(32 * 1024 + 1)])
        .current_dir(&root)
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("home/config"))
        .env_remove("GH_CONFIG_DIR")
        .env("ADLC_NEXT_SESSION", "endpoint-test")
        .env("ADLC_NEXT_STEP_TABLE", "signals-fixture")
        .env("ADLC_AI_GATEWAY_URL", gateway.url())
        .env("AI_GATEWAY_API_KEY", secret("gateway"))
        .env("ADLC_JUDGE_URL", endpoint.url())
        .env("ADLC_JUDGE_API_KEY", secret("endpoint"))
        .env("ADLC_JUDGE_MODEL", "acme/endpoint")
        .output()
        .unwrap();
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(started["ok"], true, "{started}");
    assert!(endpoint.requests().is_empty());
    assert_eq!(gateway.requests().len(), 1);
    assert!(evidence(&root, &started).contains("state over 32 KiB"));
}

#[test]
fn system_one_defaults_model_and_redacts_response_metadata() {
    if signing_fixture::isolated(
        "judge_endpoint::system_one_defaults_model_and_redacts_response_metadata",
    ) {
        return;
    }
    let root = repo("system-one-default-metadata");
    let key = secret("endpoint");
    let endpoint = Stub::start(vec![Response::json(
        200,
        json!({
            "id":key, "model":key, "provider":key,
            "answers":{"s0":{"type":"noul","noul":0.7},"s1":{"type":"noul","noul":0.19}},
            "usage":{"input_tokens":17,"output_tokens":3}
        }),
    )]);
    let gateway = Stub::start(vec![]);
    let started = start_with_model(&root, &gateway, &endpoint, "", &key, None);
    assert_eq!(started["ok"], true, "{started}");
    let requests = endpoint.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/systemone");
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "jev-latest");
    assert!(gateway.requests().is_empty());
    let saved = evidence(&root, &started);
    assert!(!saved.contains(&key), "{saved}");
    let spend = std::fs::read_to_string(root.join(format!(
        ".git/adlc-next/runs/{}/spend.jsonl",
        started["run"].as_str().unwrap()
    )))
    .unwrap();
    let entry: Value = serde_json::from_str(spend.trim()).unwrap();
    assert_eq!(entry["tokens_in"], 17);
    assert_eq!(entry["tokens_out"], 3);
    assert!(entry["cost_usd"].is_null());
}

#[cfg(unix)]
#[test]
fn system_one_key_is_not_in_curl_argv_or_environment() {
    use std::os::unix::fs::PermissionsExt;
    if signing_fixture::isolated(
        "judge_endpoint::system_one_key_is_not_in_curl_argv_or_environment",
    ) {
        return;
    }
    let root = repo("system-one-curl-secrets");
    let key = secret("endpoint");
    let endpoint = Stub::start(vec![system_one_reply(
        json!({
            "s0":{"type":"noul","noul":0.7},
            "s1":{"type":"noul","noul":0.19}
        }),
        None,
    )]);
    let wrapper = adlc_conformance::target_scratch!("system-one-curl-wrapper");
    let program = wrapper.join("system-one-curl-wrapper");
    std::fs::write(&program, format!("#!/bin/sh\ncase \"$*\" in *'{key}'*) exit 98;; esac\n[ -z \"${{ADLC_JUDGE_API_KEY+x}}\" ] || exit 99\n[ -z \"${{AI_GATEWAY_API_KEY+x}}\" ] || exit 99\nexec curl \"$@\"\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let out = support::command()
        .args(["start", "Edit README.md"])
        .current_dir(&root)
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("home/config"))
        .env_remove("GH_CONFIG_DIR")
        .env_remove("AI_GATEWAY_API_KEY")
        .env("ADLC_CURL", &program)
        .env("ADLC_NEXT_SESSION", "endpoint-test")
        .env("ADLC_NEXT_STEP_TABLE", "signals-fixture")
        .env("ADLC_JUDGE_URL", endpoint.url())
        .env("ADLC_JUDGE_API_KEY", &key)
        .env("ADLC_JUDGE_MODEL", "acme/endpoint")
        .output()
        .unwrap();
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(started["ok"], true, "{started}");
    let requests = endpoint.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/systemone");
    assert_eq!(
        requests[0].headers.get("authorization"),
        Some(&format!("Bearer {key}"))
    );
    assert!(!evidence(&root, &started).contains(&key));
}

#[test]
fn system_one_base_without_v1_reaches_same_path() {
    if signing_fixture::isolated("judge_endpoint::system_one_base_without_v1_reaches_same_path") {
        return;
    }
    let root = repo("system-one-base");
    let endpoint = Stub::start(vec![system_one_reply(
        json!({
            "s0":{"type":"noul","noul":0.7},
            "s1":{"type":"noul","noul":0.19}
        }),
        None,
    )]);
    let url = endpoint.url();
    let base = url.strip_suffix("/v1").unwrap();
    let out = support::command()
        .args(["start", "Edit README.md"])
        .current_dir(&root)
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("home/config"))
        .env_remove("GH_CONFIG_DIR")
        .env_remove("AI_GATEWAY_API_KEY")
        .env("ADLC_NEXT_SESSION", "endpoint-test")
        .env("ADLC_NEXT_STEP_TABLE", "signals-fixture")
        .env("ADLC_JUDGE_URL", base)
        .env("ADLC_JUDGE_API_KEY", secret("endpoint"))
        .env("ADLC_JUDGE_MODEL", "acme/endpoint")
        .output()
        .unwrap();
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(started["ok"], true, "{started}");
    let requests = endpoint.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/systemone");
}

#[test]
fn system_one_spend_uses_response_model_or_namespaced_configured_model() {
    if signing_fixture::isolated(
        "judge_endpoint::system_one_spend_uses_response_model_or_namespaced_configured_model",
    ) {
        return;
    }
    for (index, response_model, expected) in [
        (0, Some("returned-model"), "returned-model"),
        (1, None, "judge-endpoint/acme/endpoint"),
    ] {
        let root = repo(&format!("system-one-model-{index}"));
        let mut response = json!({"answers":{"s0":{"type":"noul","noul":0.7},"s1":{"type":"noul","noul":0.19}},"usage":{"input_tokens":17,"output_tokens":3,"cost":0.012}});
        if let Some(model) = response_model {
            response["model"] = json!(model);
        }
        let endpoint = Stub::start(vec![Response::json(200, response)]);
        let gateway = Stub::start(vec![]);
        let started = start(&root, &gateway, &endpoint, "", &secret("endpoint"));
        assert_eq!(started["ok"], true, "{started}");
        assert_eq!(endpoint.requests()[0].path, "/v1/systemone");
        assert!(gateway.requests().is_empty());
        let spend = std::fs::read_to_string(root.join(format!(
            ".git/adlc-next/runs/{}/spend.jsonl",
            started["run"].as_str().unwrap()
        )))
        .unwrap();
        let entry: Value = serde_json::from_str(spend.trim()).unwrap();
        assert_eq!(entry["model"], expected);
        assert_eq!(entry["tokens_in"], 17);
        assert_eq!(entry["tokens_out"], 3);
        assert_eq!(entry["cost_usd"], 0.012);
    }
}

#[test]
fn system_one_stall_falls_back_once_within_judge_wall_limit() {
    use std::time::{Duration, Instant};

    if signing_fixture::isolated(
        "judge_endpoint::system_one_stall_falls_back_once_within_judge_wall_limit",
    ) {
        return;
    }
    let root = repo("system-one-stall");
    let endpoint_key = secret("endpoint");
    let gateway_key = secret("gateway");
    // The cheap call limit is 60 s; hold the connection past it.
    let endpoint = Stub::start(vec![Response::stall(Duration::from_secs(70))]);
    let gateway = Stub::start(vec![completion(
        "acme/small",
        &format!("fallback {endpoint_key} {gateway_key}"),
    )]);
    let before = Instant::now();
    let started = start(&root, &gateway, &endpoint, &gateway_key, &endpoint_key);
    let elapsed = before.elapsed();
    eprintln!("stalled judge start elapsed: {elapsed:?}");
    // The documented default judge wall limit is 145 s, including both calls.
    assert!(elapsed < Duration::from_secs(145), "{elapsed:?}");
    assert_eq!(started["ok"], true, "{started}");
    let endpoint_requests = endpoint.requests();
    assert_eq!(endpoint_requests.len(), 1);
    assert_eq!(endpoint_requests[0].path, "/v1/systemone");
    let gateway_requests = gateway.requests();
    assert_eq!(gateway_requests.len(), 1);
    let body: Value = serde_json::from_str(&gateway_requests[0].body).unwrap();
    assert_eq!(body["model"], "acme/small");

    let dir = root.join(format!(
        ".git/adlc-next/runs/{}",
        started["run"].as_str().unwrap()
    ));
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let events: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let switch = events
        .iter()
        .find(|event| event["event"] == "model-fallback")
        .unwrap();
    assert_eq!(switch["to"], "acme/small");
    let reason = switch["reason"].as_str().unwrap();
    assert!(
        reason.contains("timed out") && reason.contains("ADLC_JUDGE_URL"),
        "{reason}"
    );
    let judge = events
        .iter()
        .find(|event| event["event"] == "judge")
        .unwrap();
    assert_eq!(judge["model"], "acme/small");
    assert_eq!(judge["source"], "fallback");
    let note = judge["note"].as_str().unwrap();
    assert!(
        note.contains("timed out") && note.contains("fallback acme/small answers"),
        "{note}"
    );
    let saved = evidence(&root, &started);
    assert!(saved.contains("judge: fallback"), "{saved}");
    assert!(
        !saved.contains(&endpoint_key) && !saved.contains(&gateway_key),
        "{saved}"
    );
}

#[test]
fn system_one_http_errors_fall_back_once() {
    if signing_fixture::isolated("judge_endpoint::system_one_http_errors_fall_back_once") {
        return;
    }
    for status in [401, 500] {
        let root = repo(&format!("system-one-http-{status}"));
        let endpoint_key = secret("endpoint");
        let endpoint = Stub::start(vec![Response::text(
            status,
            format!("failure {endpoint_key}"),
        )]);
        let gateway = Stub::start(vec![completion("acme/small", "fallback")]);
        let started = start(
            &root,
            &gateway,
            &endpoint,
            &secret("gateway"),
            &endpoint_key,
        );
        assert_eq!(started["ok"], true, "{started}");
        assert_eq!(endpoint.requests()[0].path, "/v1/systemone");
        assert_eq!(gateway.requests().len(), 1);
        let saved = evidence(&root, &started);
        assert!(!saved.contains(&endpoint_key), "{saved}");
    }
}
