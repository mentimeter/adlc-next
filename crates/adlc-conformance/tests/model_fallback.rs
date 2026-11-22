//! Contract checks for provider fallback.
use adlc_models::{
    ApiKey, GatewayProvider, ModelsConfig, ProviderError, Role,
    call::{FallbackCall, call_with_fallback},
    stub::{Response, Stub},
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

fn model_requests(stub: &Stub) -> Vec<String> {
    stub.requests()
        .iter()
        .map(|request| {
            serde_json::from_str::<Value>(&request.body).unwrap()["model"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn check(status: u16, pinned: bool, missing: bool) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "model-contract-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let roles = if pinned {
        json!({"reviewer.test":"acme/first"})
    } else {
        json!({})
    };
    let config = ModelsConfig::from_config_json(Some(
        &json!({"models":{"strengths":{"mid":["acme/first","globex/second"]},"roles":roles}})
            .to_string(),
    ))
    .unwrap();
    let resolution = adlc_models::resolve(&config, &Role::Reviewer("test".into()));
    let catalogue = if missing {
        json!({"data":[{"id":"globex/second"}]})
    } else {
        json!({"data":[{"id":"acme/first"},{"id":"globex/second"}]})
    };
    let completion = || {
        Response::json(
            200,
            json!({"model":"globex/second","choices":[{"message":{"content":"{\"answer\":\"ok\"}"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
        )
    };
    let responses = if missing {
        vec![completion()]
    } else {
        vec![Response::text(status, "unavailable".into()), completion()]
    };
    let stub = Stub::with_catalogue(responses, Response::json(200, catalogue));
    let key = ["synthetic", "conformance", &std::process::id().to_string()].join("-");
    let provider = GatewayProvider::new(ApiKey::new(key).unwrap(), &stub.url()).unwrap();
    let answer = call_with_fallback(
        &provider,
        &config,
        &resolution,
        FallbackCall {
            step: "review",
            packet: "data",
            schema: json!({"type":"object"}),
            spend: Some(&dir.join("spend.jsonl")),
            log: Some(&dir.join("log.jsonl")),
            builder_family: Some("other"),
            reviewer_families: &[],
            deadline: None,
        },
    );
    if pinned || status == 401 {
        assert!(
            matches!(answer.reply, Err(ProviderError::Http { status: actual, .. }) if actual == status)
        );
        assert_eq!(model_requests(&stub), ["acme/first"]);
        assert!(!dir.join("log.jsonl").exists());
    } else {
        assert!(answer.reply.is_ok());
        let expected: &[&str] = if missing {
            &["globex/second"]
        } else {
            &["acme/first", "globex/second"]
        };
        assert_eq!(model_requests(&stub), expected);
        let event: Value = serde_json::from_str(
            std::fs::read_to_string(dir.join("log.jsonl"))
                .unwrap()
                .trim(),
        )
        .unwrap();
        assert_eq!(event["event"], "model-fallback");
        assert!(event["ts"].as_u64().is_some());
        assert!(event["reason"].as_str().unwrap().len() <= 500);
        assert_eq!(event["from"], "acme/first");
        assert_eq!(event["to"], "globex/second");
        if missing {
            assert_eq!(event["reason"], "not listed");
        } else {
            assert!(
                event["reason"]
                    .as_str()
                    .unwrap()
                    .contains(&status.to_string())
            );
        }
    }
}

#[test]
fn fallback_and_handover_follow_the_contract() {
    for status in [400, 404, 408, 429, 500, 503] {
        check(status, false, false);
    }
    check(401, false, false);
    check(404, true, false);
    check(200, false, true);
}

#[test]
fn no_listed_alternative_calls_the_resolved_model() {
    let stub = Stub::with_catalogue(
        vec![Response::json(
            200,
            json!({"model":"acme/first","choices":[{"message":{"content":"{\"answer\":\"ok\"}"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
        )],
        Response::json(200, json!({"data":[]})),
    );
    let key = ["synthetic", "conformance", &std::process::id().to_string()].join("-");
    let provider = GatewayProvider::new(ApiKey::new(key).unwrap(), &stub.url()).unwrap();
    let config = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"mid":["acme/first","globex/second"]}}}"#,
    ))
    .unwrap();
    let resolution = adlc_models::resolve(&config, &Role::Reviewer("test".into()));
    let answer = call_with_fallback(
        &provider,
        &config,
        &resolution,
        FallbackCall {
            step: "review",
            packet: "data",
            schema: json!({}),
            spend: None,
            log: None,
            builder_family: None,
            reviewer_families: &[],
            deadline: None,
        },
    );
    assert!(answer.reply.is_ok());
    assert_eq!(model_requests(&stub), ["acme/first"]);
}

#[test]
fn judge_endpoint_without_gateway_key_follows_the_contract() {
    const CHILD: &str = "ADLC_CONFORMANCE_JUDGE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let provider = adlc_models::JudgeProvider::from_env().unwrap();
        let ask = adlc_models::SystemOneAsk {
            state: "data".into(),
            questions: serde_json::Map::from_iter([(
                "s0".into(),
                json!({"type":"noul","instructions":"Classify"}),
            )]),
            map: |value| value.get("answers").cloned(),
        };
        let answer = adlc_models::call_judge_with(
            &provider,
            &ModelsConfig::builtin(),
            "signals",
            "data",
            json!({"type":"object"}),
            None,
            &|value| value.get("s0").is_some(),
            Some(&ask),
        );
        assert_eq!(answer.source, adlc_models::JudgeSource::Jev);
        assert_eq!(answer.model.as_str(), "judge-endpoint/acme/endpoint");
        assert!(answer.note.unwrap().contains("127.0.0.1"));
        let reply = answer.reply.unwrap();
        let key = std::env::var("ADLC_JUDGE_API_KEY").unwrap();
        assert!(!reply.answer.to_string().contains(&key));
        return;
    }
    let key = ["synthetic", "endpoint", &std::process::id().to_string()].join("-");
    let endpoint = Stub::start(vec![Response::json(
        200,
        json!({"model":"acme/endpoint","answers":{"s0":{"type":"noul","noul":0.7,"metadata":key}},"usage":{"input_tokens":1,"output_tokens":1}}),
    )]);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "judge_endpoint_without_gateway_key_follows_the_contract",
        ])
        .env(CHILD, "1")
        .env_remove("AI_GATEWAY_API_KEY")
        .env_remove("ADLC_CURL")
        .env_remove("ADLC_AI_GATEWAY_URL")
        .env("ADLC_JUDGE_URL", endpoint.url())
        .env("ADLC_JUDGE_API_KEY", &key)
        .env("ADLC_JUDGE_MODEL", "acme/endpoint")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(endpoint.requests().len(), 1);
    assert!(endpoint.catalogue_requests().is_empty());
}

#[test]
fn contract_specifies_system_one_signal_judge() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let contract = std::fs::read_to_string(root.join("docs/contract.md")).unwrap();
    for term in ["/v1/systemone", "jev-latest", "32 KiB", "0.20", "0.70"] {
        assert!(contract.contains(term), "contract must specify {term}");
    }
}

#[test]
fn contract_names_the_endpoint_and_fallback_evidence() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let contract = std::fs::read_to_string(root.join("docs/contract.md")).unwrap();
    for term in [
        "ADLC_JUDGE_URL",
        "ADLC_JUDGE_API_KEY",
        "ADLC_JUDGE_MODEL",
        "model-fallback",
        "GH_CONFIG_DIR",
    ] {
        assert!(contract.contains(term), "contract must name {term}");
    }
    for rule in [
        "HTTP 400, 404, 408, 429 or 5xx",
        "A pinned resolution never falls back.",
    ] {
        assert!(
            contract.contains(rule),
            "contract must state the fallback rule {rule:?}"
        );
    }
}
