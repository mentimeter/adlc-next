use crate::support;

use adlc_models::{
    ApiKey, GatewayProvider, ModelsConfig,
    stub::{Response, Stub},
};
use adlc_review::{
    packet::Packet,
    run::{Status, run_reviewers},
};
use serde_json::{Value, json};
use support::Repo;

fn config(pinned: bool) -> ModelsConfig {
    let roles = if pinned {
        json!({"reviewer.correctness":"globex/one"})
    } else {
        json!({})
    };
    ModelsConfig::from_config_json(Some(
        &json!({"models":{
            "strengths":{"mid":["acme/builder","globex/one","acme/second","globex/two"]},
            "roles":roles
        }})
        .to_string(),
    ))
    .unwrap()
}

fn packet() -> Packet {
    serde_json::from_value(json!({
        "round":1,"from":"a","to":"b","documents_from":"a",
        "files":[],"spec":"spec","ticket":"ticket","guides":{},"lint":{"ignores":[],"advice":[]}
    }))
    .unwrap()
}

fn completion() -> Response {
    Response::json(
        200,
        json!({"id":"reply","model":"globex/two","choices":[{"message":{"content":"{\"findings\":[]}"}}],"usage":{"prompt_tokens":1,"completion_tokens":1,"cost":0.0}}),
    )
}

fn run(stub: &Stub, cfg: &ModelsConfig, repo: &Repo) -> adlc_review::run::ReviewResult {
    let key = ["synthetic", "value"].join("-");
    let provider = GatewayProvider::new(ApiKey::new(key).unwrap(), &stub.url()).unwrap();
    run_reviewers(
        &provider,
        cfg,
        &packet(),
        &["correctness".into()],
        &repo.dir,
    )
    .unwrap()
    .remove(0)
}

#[test]
fn second_opinion_retries_the_next_candidate() {
    let repo = Repo::default();
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"mid":"acme/builder","frontier":["globex/one","globex/two"]}}}"#,
    ))
    .unwrap();
    let builder = adlc_models::resolve(&cfg, &adlc_models::Role::Builder);
    let resolution = adlc_models::resolve_second_opinion(&cfg, &builder, &[]).unwrap();
    let stub = Stub::with_catalogue(
        vec![Response::text(404, "unavailable".into()), completion()],
        Response::json(
            200,
            json!({"data":[{"id":"globex/one"},{"id":"acme/second"},{"id":"globex/two"}]}),
        ),
    );
    let key = ["synthetic", "value"].join("-");
    let provider = GatewayProvider::new(ApiKey::new(key).unwrap(), &stub.url()).unwrap();
    let result = adlc_review::run::run_second_opinion(
        &provider,
        &cfg,
        &resolution,
        &[],
        &packet(),
        &repo.dir,
    )
    .unwrap();
    assert!(matches!(result.status, Status::Passed));
    assert_eq!(models(&stub), ["globex/one", "globex/two"]);
    assert_eq!(result.model, "globex/two");
}

#[test]
fn slow_first_second_opinion_failure_leaves_no_time_for_another_call() {
    let repo = Repo::default();
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"mid":"acme/builder","frontier":["globex/one","globex/two"]}}}"#,
    ))
    .unwrap();
    let builder = adlc_models::resolve(&cfg, &adlc_models::Role::Builder);
    let resolution = adlc_models::resolve_second_opinion(&cfg, &builder, &[]).unwrap();
    let stub = Stub::with_catalogue(
        vec![
            Response::stall(std::time::Duration::from_secs(6)),
            completion(),
        ],
        Response::json(
            200,
            json!({"data":[{"id":"globex/one"},{"id":"globex/two"}]}),
        ),
    );
    let key = ["synthetic", "value"].join("-");
    let provider = GatewayProvider::new(ApiKey::new(key).unwrap(), &stub.url()).unwrap();
    let result = adlc_review::run::run_second_opinion(
        &provider,
        &cfg,
        &resolution,
        &[],
        &packet(),
        &repo.dir,
    )
    .unwrap();
    assert!(matches!(result.status, Status::Failed));
    assert_eq!(models(&stub), ["globex/one"]);
}

#[test]
fn slow_first_review_failure_leaves_no_time_for_another_call() {
    let repo = Repo::default();
    let stub = Stub::with_catalogue(
        vec![
            Response::stall(std::time::Duration::from_secs(1)),
            completion(),
        ],
        Response::json(
            200,
            json!({"data":[{"id":"globex/one"},{"id":"globex/two"}]}),
        ),
    );
    // The step budget ends 60 s from now: after the first call fails, less than a mid call limit
    // (180 s) is left. The budget leaves room for a loaded host, so the call fails, not times out.
    let key = ["synthetic", "value"].join("-");
    let provider = GatewayProvider::new(ApiKey::new(key).unwrap(), &stub.url())
        .unwrap()
        .with_deadline(std::time::Instant::now() + std::time::Duration::from_secs(60));
    let result = run_reviewers(
        &provider,
        &config(false),
        &packet(),
        &["correctness".into()],
        &repo.dir,
    )
    .unwrap()
    .remove(0);
    assert!(matches!(result.status, Status::Failed));
    assert_eq!(models(&stub), ["globex/one"]);
    let error = result.error.unwrap();
    let error = error.to_lowercase();
    assert!(
        !error.contains("timed out") && !error.contains("deadline"),
        "{error}"
    );
}

#[test]
fn reviewer_timeout_never_falls_back() {
    let repo = Repo::default();
    let stub = Stub::with_catalogue(
        vec![
            Response::stall(std::time::Duration::from_millis(800)),
            completion(),
        ],
        Response::json(
            200,
            json!({"data":[{"id":"globex/one"},{"id":"acme/second"},{"id":"globex/two"}]}),
        ),
    );
    let key = ["synthetic", "value"].join("-");
    let provider = GatewayProvider::new(ApiKey::new(key).unwrap(), &stub.url())
        .unwrap()
        .with_deadline(std::time::Instant::now() + std::time::Duration::from_millis(200));
    let result = run_reviewers(
        &provider,
        &config(false),
        &packet(),
        &["correctness".into()],
        &repo.dir,
    )
    .unwrap()
    .remove(0);
    assert!(matches!(result.status, Status::Failed));
    assert_eq!(models(&stub), ["globex/one"]);
    assert!(result.error.unwrap().to_lowercase().contains("tim"));
}

#[test]
fn fallback_event_has_timestamp_and_capped_reason() {
    for text in ["x".repeat(1200), "å".repeat(600)] {
        let repo = Repo::default();
        let stub = Stub::with_catalogue(
            vec![Response::text(404, text), completion()],
            Response::json(
                200,
                json!({"data":[{"id":"globex/one"},{"id":"globex/two"}]}),
            ),
        );
        assert!(matches!(
            run(&stub, &config(false), &repo).status,
            Status::Passed
        ));
        let log = std::fs::read_to_string(repo.dir.join("log.jsonl")).unwrap();
        let event: Value = serde_json::from_str(log.trim()).unwrap();
        assert!(event["ts"].as_u64().is_some());
        assert!(event["reason"].as_str().unwrap().len() <= 500);
    }
}

#[test]
fn fallback_log_scrubs_other_secret_forms() {
    let repo = Repo::default();
    let secret = ["synthetic", "private", &std::process::id().to_string()].join("-");
    let stub = Stub::with_catalogue(
        vec![
            Response::text(404, format!("password={secret}")),
            completion(),
        ],
        Response::json(
            200,
            json!({"data":[{"id":"globex/one"},{"id":"globex/two"}]}),
        ),
    );
    assert!(matches!(
        run(&stub, &config(false), &repo).status,
        Status::Passed
    ));
    let log = std::fs::read_to_string(repo.dir.join("log.jsonl")).unwrap();
    assert!(!log.contains(&secret), "{log}");
}

/// A failed fallback call walks on to the next candidate while the step budget holds a call.
#[test]
fn reviewer_walks_on_after_a_failed_fallback() {
    let repo = Repo::default();
    let stub = Stub::with_catalogue(
        vec![
            Response::text(500, "unavailable".into()),
            Response::text(500, "still unavailable".into()),
            completion(),
        ],
        Response::json(
            200,
            json!({"data":[{"id":"globex/one"},{"id":"acme/second"},{"id":"globex/two"}]}),
        ),
    );
    let result = run(&stub, &config(false), &repo);
    assert!(matches!(result.status, Status::Passed));
    assert_eq!(models(&stub), ["globex/one", "globex/two", "acme/second"]);
    assert_eq!(result.model, "acme/second");
    let log = std::fs::read_to_string(repo.dir.join("log.jsonl")).unwrap();
    assert_eq!(log.matches("model-fallback").count(), 2, "{log}");
    assert!(log.contains("still unavailable"), "{log}");
}

fn models(stub: &Stub) -> Vec<String> {
    stub.requests()
        .iter()
        .map(|r| {
            serde_json::from_str::<Value>(&r.body).unwrap()["model"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn reviewer_uses_next_other_family_model_and_records_fallback() {
    for status in [404, 500] {
        let repo = Repo::default();
        let stub = Stub::with_catalogue(
            vec![Response::text(status, "unavailable".into()), completion()],
            Response::json(
                200,
                json!({"data":[{"id":"globex/one"},{"id":"acme/second"},{"id":"globex/two"}]}),
            ),
        );
        let result = run(&stub, &config(false), &repo);
        assert!(matches!(result.status, Status::Passed));
        assert_eq!(models(&stub), ["globex/one", "globex/two"]);
        assert_eq!(result.model, "globex/two");
        let events = std::fs::read_to_string(repo.dir.join("log.jsonl")).unwrap();
        let event: Value = serde_json::from_str(
            events
                .lines()
                .find(|l| l.contains("model-fallback"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(event["role"], "reviewer.correctness");
        assert_eq!(event["from"], "globex/one");
        assert_eq!(event["to"], "globex/two");
        assert!(
            event["reason"]
                .as_str()
                .unwrap()
                .contains(&status.to_string())
        );
    }
}

#[test]
fn reviewer_skips_unlisted_model_and_records_fallback() {
    let repo = Repo::default();
    let stub = Stub::with_catalogue(
        vec![completion()],
        Response::json(200, json!({"data":[{"id":"globex/two"}]})),
    );
    let result = run(&stub, &config(false), &repo);
    assert!(matches!(result.status, Status::Passed));
    assert_eq!(models(&stub), ["globex/two"]);
    let events = std::fs::read_to_string(repo.dir.join("log.jsonl")).unwrap();
    assert!(events.contains("not listed"));
}

#[test]
fn reviewer_auth_failure_and_pin_never_fall_back() {
    for (status, pinned) in [(401, false), (404, true)] {
        let repo = Repo::default();
        let stub = Stub::with_catalogue(
            vec![Response::text(status, "unavailable".into()), completion()],
            Response::json(
                200,
                json!({"data":[{"id":"globex/one"},{"id":"acme/second"},{"id":"globex/two"}]}),
            ),
        );
        let result = run(&stub, &config(pinned), &repo);
        assert!(matches!(result.status, Status::Failed));
        assert_eq!(models(&stub), ["globex/one"]);
        assert!(result.error.unwrap().contains(&status.to_string()));
    }
}
