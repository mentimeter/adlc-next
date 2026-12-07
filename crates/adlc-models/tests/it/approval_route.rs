#[path = "../../../adlc-signals/src/approval.rs"]
mod approval;
use crate::support;

use adlc_models::{
    JudgeProvider, ProviderError, call_judge_once_with_ask,
    stub::{Response, Stub},
};
use serde_json::{Value, json};
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn approval_route_child() {
    if std::env::var_os("ADLC_TEST_APPROVAL_CHILD").is_none() {
        return;
    }
    let data = json!({"prompt":"A plan was shown.","answer":"Yes, proceed."});
    let ask = approval::ask(&data);
    let provider = JudgeProvider::from_env().unwrap().with_deadline(
        Instant::now()
            + Duration::from_millis(
                std::env::var("ADLC_TEST_APPROVAL_BUDGET")
                    .unwrap()
                    .parse()
                    .unwrap(),
            ),
    );
    let spend = std::env::var_os("ADLC_TEST_APPROVAL_SPEND").unwrap();
    let result = call_judge_once_with_ask(
        &provider,
        &support::config(),
        "plan-approval",
        &data.to_string(),
        json!({"type":"object"}),
        Some(std::path::Path::new(&spend)),
        Some(&ask),
    );
    let reply = match result.reply {
        Ok(reply) => {
            json!({"ok":true,"reply":{"answer":reply.answer,"model":reply.model,"id":reply.id}})
        }
        Err(error) => {
            json!({"ok":false,"timeout":matches!(error, ProviderError::Timeout { .. }),"error":error.to_string()})
        }
    };
    println!("APPROVAL_RESULT={reply}");
}

fn run(endpoint: &Stub, gateway: &Stub, key: &str, budget_ms: u64) -> (Value, String) {
    run_with(endpoint, gateway, key, budget_ms, "", "acme/endpoint")
}

fn run_with(
    endpoint: &Stub,
    gateway: &Stub,
    key: &str,
    budget_ms: u64,
    suffix: &str,
    model: &str,
) -> (Value, String) {
    let (_dir, spend) = support::spend_path();
    let url = endpoint.url();
    let url = if suffix.is_empty() {
        url
    } else {
        format!("{}{suffix}", url.trim_end_matches("/v1"))
    };
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "approval_route::approval_route_child",
            "--nocapture",
        ])
        .env("ADLC_TEST_APPROVAL_CHILD", "1")
        .env("ADLC_TEST_APPROVAL_BUDGET", budget_ms.to_string())
        .env("ADLC_TEST_APPROVAL_SPEND", &spend)
        .env("ADLC_JUDGE_URL", url)
        .env("ADLC_JUDGE_API_KEY", key)
        .env("ADLC_JUDGE_MODEL", model)
        .env("ADLC_AI_GATEWAY_URL", gateway.url())
        .env("AI_GATEWAY_API_KEY", support::secret())
        .env_remove("ADLC_CURL")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&out);
    let stdout = String::from_utf8(out.stdout).unwrap();
    let result = stdout
        .lines()
        .find_map(|line| line.strip_prefix("APPROVAL_RESULT="))
        .unwrap();
    (
        serde_json::from_str(result).unwrap(),
        std::fs::read_to_string(spend).unwrap_or_default(),
    )
}

fn response(answers: Value, key: &str) -> Response {
    Response::json(
        200,
        json!({"id":key,"model":key,"provider":key,"answers":answers,"usage":{"input_tokens":17,"output_tokens":3,"cost":0.012}}),
    )
}

fn assert_one_request(endpoint: &Stub, gateway: &Stub, key: &str) {
    let requests = endpoint.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/systemone");
    assert_eq!(
        requests[0].headers.get("authorization"),
        Some(&format!("Bearer {key}"))
    );
    assert!(!requests[0].body.contains(key));
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    let state: Value = serde_json::from_str(body["state"].as_str().unwrap()).unwrap();
    assert_eq!(state["answer"], "Yes, proceed.");
    assert_eq!(body["questions"].as_object().unwrap().len(), 1);
    assert_eq!(body["questions"]["approve"]["type"], "noul");
    assert!(gateway.requests().is_empty());
    assert!(gateway.catalogue_requests().is_empty());
}

#[test]
fn approval_route_maps_answers_and_records_spend_once() {
    for (p, approved) in [(0.95, true), (0.5, false)] {
        let key = support::secret();
        let endpoint = Stub::start(vec![response(
            json!({"approve":{"type":"noul","noul":p}}),
            &key,
        )]);
        let gateway = Stub::start(vec![]);
        let (result, spend) = run(&endpoint, &gateway, &key, 10000);
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(
            result["reply"]["answer"],
            json!({"approve":approved,"note":null})
        );
        assert!(!result.to_string().contains(&key));
        assert!(!spend.contains(&key));
        let entries: Vec<Value> = spend
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["tokens_in"], 17);
        assert_eq!(entries[0]["tokens_out"], 3);
        assert_eq!(entries[0]["cost_usd"], 0.012);
        assert_one_request(&endpoint, &gateway, &key);
    }
}

#[test]
fn approval_route_http_error_does_not_fallback() {
    for status in [401, 500] {
        let key = support::secret();
        let endpoint = Stub::start(vec![Response::text(status, format!("failure {key}"))]);
        let gateway = Stub::start(vec![]);
        let (result, spend) = run(&endpoint, &gateway, &key, 10000);
        assert_eq!(result["ok"], false, "{result}");
        assert!(!result.to_string().contains(&key));
        assert!(spend.is_empty());
        assert_one_request(&endpoint, &gateway, &key);
    }
}

#[test]
fn approval_route_empty_model_uses_default() {
    for model in ["", "  \t"] {
        let key = support::secret();
        let endpoint = Stub::start(vec![response(
            json!({"approve":{"type":"noul","noul":0.95}}),
            &key,
        )]);
        let gateway = Stub::start(vec![]);
        let (result, _) = run_with(&endpoint, &gateway, &key, 10000, "", model);
        assert_eq!(result["ok"], true, "{result}");
        assert_one_request(&endpoint, &gateway, &key);
        let body: Value = serde_json::from_str(&endpoint.requests()[0].body).unwrap();
        assert_eq!(body["model"], "jev-latest");
    }
}

#[test]
fn approval_route_full_endpoint_url_is_normalized() {
    let key = support::secret();
    let endpoint = Stub::start(vec![response(
        json!({"approve":{"type":"noul","noul":0.95}}),
        &key,
    )]);
    let gateway = Stub::start(vec![]);
    let (result, _) = run_with(
        &endpoint,
        &gateway,
        &key,
        10000,
        "/v1/systemone/",
        "acme/endpoint",
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_one_request(&endpoint, &gateway, &key);
}

#[test]
fn approval_route_cost_without_tokens_records_spend() {
    for (probability, valid) in [(0.95, true), (1.5, false)] {
        let key = support::secret();
        let endpoint = Stub::start(vec![Response::json(
            200,
            json!({"model":"test-model","answers":{"approve":{"type":"noul","noul":probability}},"usage":{"cost":0.012}}),
        )]);
        let gateway = Stub::start(vec![]);
        let (result, spend) = run(&endpoint, &gateway, &key, 10000);
        assert_eq!(result["ok"], true, "{result}");
        if valid {
            assert_eq!(result["reply"]["answer"]["approve"], true);
        } else {
            assert!(result["reply"]["answer"].is_null(), "{result}");
        }
        let entries: Vec<Value> = spend
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["tokens_in"], 0);
        assert_eq!(entries[0]["tokens_out"], 0);
        assert_eq!(entries[0]["cost_usd"], 0.012);
        assert_one_request(&endpoint, &gateway, &key);
    }
}

#[test]
fn approval_route_response_model_is_scrubbed_then_capped() {
    let key = support::secret();
    let model = format!("{key}{}ééé", "a".repeat(117));
    let endpoint = Stub::start(vec![Response::json(
        200,
        json!({"model":model,"answers":{"approve":{"type":"noul","noul":0.95}},"usage":{"input_tokens":1,"output_tokens":1}}),
    )]);
    let gateway = Stub::start(vec![]);
    let (result, spend) = run(&endpoint, &gateway, &key, 10000);
    assert_eq!(result["ok"], true, "{result}");
    let expected = format!("<redacted>{}", "a".repeat(117));
    assert_eq!(result["reply"]["model"], expected);
    let entry: Value = serde_json::from_str(spend.lines().next().unwrap()).unwrap();
    assert_eq!(entry["model"], expected);
    assert!(!spend.contains(&key));
    assert_one_request(&endpoint, &gateway, &key);
}

#[test]
fn approval_route_timeout_does_not_fallback() {
    let key = support::secret();
    let endpoint = Stub::start(vec![Response::stall(Duration::from_secs(2))]);
    let gateway = Stub::start(vec![]);
    let (result, spend) = run(&endpoint, &gateway, &key, 500);
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(result["timeout"], true, "{result}");
    assert!(spend.is_empty());
    assert_one_request(&endpoint, &gateway, &key);
}

#[test]
fn approval_route_invalid_answer_is_unusable_without_fallback() {
    let key = support::secret();
    let endpoint = Stub::start(vec![response(
        json!({"approve":{"type":"noul","noul":1.5}}),
        &key,
    )]);
    let gateway = Stub::start(vec![]);
    let (result, spend) = run(&endpoint, &gateway, &key, 10000);
    assert!(
        result["ok"] == false || result["reply"]["answer"].is_null(),
        "{result}"
    );
    assert!(!result.to_string().contains(&key));
    assert!(!spend.contains(&key));
    assert_eq!(spend.lines().count(), 1);
    assert_one_request(&endpoint, &gateway, &key);
}
