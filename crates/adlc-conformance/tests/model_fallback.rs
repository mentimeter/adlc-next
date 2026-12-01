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

fn three_models(roles: Value) -> ModelsConfig {
    ModelsConfig::from_config_json(Some(
        &json!({"models":{
            "strengths":{"mid":["acme/first","globex/second","initech/third"]},
            "roles":roles
        }})
        .to_string(),
    ))
    .unwrap()
}

fn ok_reply() -> Response {
    Response::json(
        200,
        json!({"model":"acme/any","choices":[{"message":{"content":"{\"answer\":\"ok\"}"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
    )
}

fn all_listed() -> Response {
    Response::json(
        200,
        json!({"data":[{"id":"acme/first"},{"id":"globex/second"},{"id":"initech/third"},{"id":"umbrella/backup"}]}),
    )
}

fn fallback_run(
    stub: &Stub,
    config: &ModelsConfig,
    resolution: &adlc_models::Resolution,
    deadline: Option<std::time::Instant>,
    log: Option<&std::path::Path>,
) -> adlc_models::call::FallbackAnswer {
    let key = ["synthetic", "conformance", &std::process::id().to_string()].join("-");
    let provider = GatewayProvider::new(ApiKey::new(key).unwrap(), &stub.url()).unwrap();
    call_with_fallback(
        &provider,
        config,
        resolution,
        FallbackCall {
            step: "review",
            packet: "data",
            schema: json!({}),
            spend: None,
            log,
            builder_family: Some("other"),
            reviewer_families: &[],
            deadline,
        },
    )
}

fn temp_log(name: &str) -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("model-fallback-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("log.jsonl");
    let _ = std::fs::remove_file(&log);
    log
}

#[test]
fn step_budget_arithmetic_decides_each_fallback() {
    use adlc_models::call::{fits_another_call, review_step_budget};
    use std::time::Duration;
    let config = three_models(json!({}));
    let mid = adlc_models::resolve(&config, &Role::Reviewer("test".into()));
    assert_eq!(mid.timeout, Duration::from_secs(180));
    // The review step budget is one frontier call wall limit: 600 s plus 5 s.
    let budget = review_step_budget();
    assert_eq!(budget, Duration::from_secs(605));
    // A mid call that times out uses its 185 s wall limit; 420 s left holds a second call.
    let left = budget - Duration::from_secs(185);
    assert!(fits_another_call(left, &mid));
    // A second timeout leaves 235 s; a third call still fits.
    let left = left - Duration::from_secs(185);
    assert!(fits_another_call(left, &mid));
    // A third timeout leaves 50 s; no fourth call.
    let left = left - Duration::from_secs(185);
    assert!(!fits_another_call(left, &mid));
    // A frontier call that times out leaves less than another frontier call.
    let frontier = adlc_models::resolve(&config, &Role::SecondOpinion);
    assert_eq!(frontier.timeout, Duration::from_secs(600));
    assert!(!fits_another_call(
        budget - Duration::from_secs(600),
        &frontier
    ));
    assert!(fits_another_call(frontier.timeout, &frontier));
}

#[test]
fn timeout_with_room_for_a_second_call_falls_back() {
    use std::time::{Duration, Instant};
    let config = three_models(json!({}));
    let mut resolution = adlc_models::resolve(&config, &Role::Reviewer("test".into()));
    resolution.timeout = Duration::from_secs(1);
    let stub = Stub::with_catalogue(
        vec![Response::stall(Duration::from_millis(1500)), ok_reply()],
        all_listed(),
    );
    let log = temp_log("timeout-room");
    let answer = fallback_run(
        &stub,
        &config,
        &resolution,
        Some(Instant::now() + Duration::from_secs(5)),
        Some(&log),
    );
    assert!(answer.reply.is_ok(), "{:?}", answer.reply.err());
    assert_eq!(model_requests(&stub), ["acme/first", "globex/second"]);
    assert_eq!(answer.resolution.model.as_str(), "globex/second");
    let event: Value = serde_json::from_str(std::fs::read_to_string(&log).unwrap().trim()).unwrap();
    assert_eq!(event["event"], "model-fallback");
    assert!(
        event["reason"].as_str().unwrap().contains("timed out"),
        "{event}"
    );
}

#[test]
fn timeout_without_room_for_a_second_call_hands_over() {
    use std::time::{Duration, Instant};
    let config = three_models(json!({}));
    let mut resolution = adlc_models::resolve(&config, &Role::Reviewer("test".into()));
    resolution.timeout = Duration::from_secs(1);
    let stub = Stub::with_catalogue(
        vec![Response::stall(Duration::from_millis(1500)), ok_reply()],
        all_listed(),
    );
    let log = temp_log("timeout-no-room");
    let answer = fallback_run(
        &stub,
        &config,
        &resolution,
        Some(Instant::now() + Duration::from_millis(1600)),
        Some(&log),
    );
    assert!(matches!(answer.reply, Err(ProviderError::Timeout { .. })));
    assert_eq!(model_requests(&stub), ["acme/first"]);
    assert!(!log.exists());
}

#[test]
fn timeout_without_a_step_budget_hands_over() {
    use std::time::Duration;
    let config = three_models(json!({}));
    let mut resolution = adlc_models::resolve(&config, &Role::Reviewer("test".into()));
    resolution.timeout = Duration::from_secs(1);
    let stub = Stub::with_catalogue(
        vec![Response::stall(Duration::from_millis(1500)), ok_reply()],
        all_listed(),
    );
    let answer = fallback_run(&stub, &config, &resolution, None, None);
    assert!(matches!(answer.reply, Err(ProviderError::Timeout { .. })));
    assert_eq!(model_requests(&stub), ["acme/first"]);
}

#[test]
fn step_budget_allows_more_than_one_fallback() {
    use std::time::Instant;
    let config = three_models(json!({}));
    let resolution = adlc_models::resolve(&config, &Role::Reviewer("test".into()));
    let replies = || {
        vec![
            Response::text(503, "unavailable".into()),
            Response::text(429, "busy".into()),
            ok_reply(),
        ]
    };
    let stub = Stub::with_catalogue(replies(), all_listed());
    let answer = fallback_run(
        &stub,
        &config,
        &resolution,
        Some(Instant::now() + adlc_models::call::review_step_budget()),
        None,
    );
    assert!(answer.reply.is_ok());
    assert_eq!(
        model_requests(&stub),
        ["acme/first", "globex/second", "initech/third"]
    );
    // Without a step budget, at most one fallback call follows.
    let stub = Stub::with_catalogue(replies(), all_listed());
    let answer = fallback_run(&stub, &config, &resolution, None, None);
    assert!(matches!(
        answer.reply,
        Err(ProviderError::Http { status: 429, .. })
    ));
    assert_eq!(model_requests(&stub), ["acme/first", "globex/second"]);
    // A fallback never leaves the role's strength.
    let stub = Stub::with_catalogue(
        vec![
            Response::text(503, "unavailable".into()),
            Response::text(503, "unavailable".into()),
            Response::text(503, "unavailable".into()),
            ok_reply(),
        ],
        all_listed(),
    );
    let answer = fallback_run(
        &stub,
        &config,
        &resolution,
        Some(Instant::now() + adlc_models::call::review_step_budget()),
        None,
    );
    assert!(answer.reply.is_err());
    assert_eq!(model_requests(&stub).len(), 3);
}

#[test]
fn per_role_setting_turns_fallback_off() {
    use std::time::Instant;
    let config = three_models(json!({"reviewer.test":{"strength":"mid","fallback":false}}));
    let resolution = adlc_models::resolve(&config, &Role::Reviewer("test".into()));
    let log = temp_log("off");
    let stub = Stub::with_catalogue(
        vec![Response::text(503, "unavailable".into()), ok_reply()],
        all_listed(),
    );
    let answer = fallback_run(
        &stub,
        &config,
        &resolution,
        Some(Instant::now() + adlc_models::call::review_step_budget()),
        Some(&log),
    );
    assert!(matches!(
        answer.reply,
        Err(ProviderError::Http { status: 503, .. })
    ));
    assert_eq!(model_requests(&stub), ["acme/first"]);
    assert!(!log.exists());
    // Off also keeps a resolved model that the catalogue does not list.
    let stub = Stub::with_catalogue(
        vec![ok_reply()],
        Response::json(200, json!({"data":[{"id":"globex/second"}]})),
    );
    let answer = fallback_run(&stub, &config, &resolution, None, None);
    assert!(answer.reply.is_ok());
    assert_eq!(model_requests(&stub), ["acme/first"]);
}

#[test]
fn per_role_setting_names_the_fallback_model() {
    use std::time::Instant;
    let config = three_models(json!({
        "reviewer":{"strength":"mid","fallback":"umbrella/backup"},
        "second-opinion":{"strength":"mid","fallback":"umbrella/backup"}
    }));
    for role in [Role::Reviewer("test".into()), Role::SecondOpinion] {
        let resolution = adlc_models::resolve(&config, &role);
        let log = temp_log(role.as_str().as_str());
        let stub = Stub::with_catalogue(
            vec![
                Response::text(503, "unavailable".into()),
                Response::text(503, "unavailable".into()),
                ok_reply(),
            ],
            all_listed(),
        );
        let answer = fallback_run(
            &stub,
            &config,
            &resolution,
            Some(Instant::now() + adlc_models::call::review_step_budget()),
            Some(&log),
        );
        assert!(answer.reply.is_err(), "{role:?}");
        assert_eq!(
            model_requests(&stub),
            ["acme/first", "umbrella/backup"],
            "{role:?}"
        );
        assert_eq!(answer.resolution.model.as_str(), "umbrella/backup");
        assert_eq!(answer.resolution.timeout, resolution.timeout);
        let event: Value =
            serde_json::from_str(std::fs::read_to_string(&log).unwrap().trim()).unwrap();
        assert_eq!(event["to"], "umbrella/backup");
    }
}

#[test]
fn per_role_fallback_setting_is_checked() {
    let parse = |roles: Value| {
        ModelsConfig::from_config_json(Some(&json!({"models":{"roles":roles}}).to_string()))
    };
    for roles in [
        json!({"reviewer.test":{"model":"acme/first","fallback":false}}),
        json!({"judge":{"strength":"cheap","fallback":false}}),
        json!({"builder":{"strength":"mid","fallback":"acme/other"}}),
        json!({"reviewer.test":{"strength":"mid","fallback":"no-slash"}}),
        json!({"reviewer.test":{"strength":"mid","fallback":3}}),
    ] {
        let error = parse(roles.clone()).unwrap_err().to_string();
        assert!(error.contains(".fallback"), "{roles}: {error}");
        assert!(error.contains("Fix the file"), "{roles}: {error}");
    }
    for roles in [
        json!({"reviewer.test":{"strength":"mid","fallback":true}}),
        json!({"reviewer":{"strength":"mid","fallback":false}}),
        json!({"second-opinion":{"strength":"frontier","fallback":"acme/other"}}),
    ] {
        assert!(parse(roles.clone()).is_ok(), "{roles}");
    }
}

#[test]
fn contract_states_the_step_budget_fallback_rules() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let contract = std::fs::read_to_string(root.join("docs/contract.md")).unwrap();
    for rule in [
        "A timeout falls back only when the time left in the step budget holds a full call",
        "A fallback never moves to another strength.",
        "`fallback`",
        "The judge keeps its preferred-attempt rule",
    ] {
        assert!(
            contract.contains(rule),
            "contract must state the fallback rule {rule:?}"
        );
    }
}
