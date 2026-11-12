mod support;
use adlc_models::{
    stub::{Response, Stub},
    *,
};
use serde_json::{Value, json};

#[test]
fn bad_reply_next_actions_match_the_failure() {
    let mut no_usage = support::completion();
    no_usage.as_object_mut().unwrap().remove("usage");
    let mut no_model = support::completion();
    no_model.as_object_mut().unwrap().remove("model");
    let stub = Stub::start(vec![
        Response::json(200, no_usage),
        Response::json(200, no_model),
        Response::text(200, "x".repeat(2 * 1024 * 1024 + 1)),
    ]);
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    for fix in [
        "usage and model metadata",
        "usage and model metadata",
        "2 MiB",
    ] {
        let error = provider.send(&support::request()).unwrap_err();
        assert!(error.next_action().contains(fix), "{error}");
        assert!(error.to_string().contains(fix), "{error}");
        assert!(!error.next_action().contains("JSON schema"), "{error}");
    }
}

#[test]
fn gateway_sends_typed_request_and_reads_usage_and_cost() {
    let stub = Stub::start(vec![Response::json(200, support::completion())]);
    let raw = support::secret();
    let provider = GatewayProvider::new(ApiKey::new(raw.clone()).unwrap(), &stub.url()).unwrap();
    let reply = provider.send(&support::request()).unwrap();
    assert_eq!(reply.answer, json!({"answer":"pong"}));
    assert_eq!(reply.usage.tokens_in, 10);
    assert_eq!(reply.usage.tokens_out, 4);
    assert_eq!(reply.usage.cost_usd, Some(0.02));
    assert_eq!(reply.id.as_deref(), Some("generation-1"));
    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert_eq!(
        requests[0].headers["authorization"],
        format!("Bearer {raw}")
    );
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "acme/small");
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][1]["content"], "ping");
    assert_eq!(body["reasoning_effort"], "high");
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(
        body["response_format"]["json_schema"]["schema"],
        support::request().schema
    );
}

#[test]
fn error_echo_is_scrubbed_and_names_key_fix() {
    let raw = support::secret();
    let stub = Stub::start(vec![Response::text(401, format!("Rejected Bearer {raw}"))]);
    let provider = GatewayProvider::new(ApiKey::new(raw.clone()).unwrap(), &stub.url()).unwrap();
    let error = provider.send(&support::request()).unwrap_err();
    assert!(!format!("{error:?} {error}").contains(&raw));
    assert!(error.to_string().contains(ApiKey::ENV));
}

#[test]
fn non_json_content_is_bad_reply_and_missing_cost_is_unknown() {
    let mut no_cost = support::completion();
    no_cost["usage"].as_object_mut().unwrap().remove("cost");
    let mut bad = support::completion();
    bad["choices"][0]["message"]["content"] = json!("not JSON");
    let stub = Stub::start(vec![
        Response::json(200, no_cost),
        Response::json(200, bad),
        Response::text(200, "not JSON".into()),
    ]);
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    assert_eq!(
        provider.send(&support::request()).unwrap().usage.cost_usd,
        None
    );
    for _ in 0..2 {
        assert!(matches!(
            provider.send(&support::request()),
            Err(ProviderError::BadReply { .. })
        ));
    }
}

#[test]
fn safe_bases_are_accepted() {
    // Construction validates URLs without connecting to any of these hosts.
    for base in [
        "https://ai-gateway.vercel.sh/v1",
        "http://[::1]:12345/v1",
        "http://localhost:12345/v1",
    ] {
        assert!(
            GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), base).is_ok(),
            "{base}"
        );
    }
}

#[test]
fn unsafe_base_urls_are_refused_before_sending() {
    for base in [
        "http://example.test/v1",
        "http://127.0.0.1.evil.test/v1",
        "http://localhost.evil.test/v1",
        "http://localhost@evil.test/v1",
        "http://[::ffff:127.0.0.1]/v1",
        "file:///v1",
        "https://user:pass@example.test/v1",
        "http://127.0.0.1/v1?key=value",
        "http://127.0.0.1/v1#fragment",
    ] {
        assert!(
            GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), base).is_err(),
            "{base}"
        );
    }
}
