use crate::support;
use adlc_models::*;
use serde_json::json;
use std::time::{Duration, Instant};

#[test]
fn curl_max_time_follows_the_request_timeout() {
    let key = ApiKey::new(support::secret()).unwrap();
    for seconds in [1, 60, 180, 600] {
        let request = gateway::build_curl_request_with_timeout(
            &key,
            "http://127.0.0.1/v1",
            &json!({}),
            Duration::from_secs(seconds),
        )
        .unwrap();
        assert!(
            request
                .argv()
                .windows(2)
                .any(|args| args == ["--max-time", &seconds.to_string()])
        );
    }
    let request = gateway::build_curl_request(&key, "http://127.0.0.1/v1", &json!({})).unwrap();
    assert!(
        request
            .argv()
            .windows(2)
            .any(|args| args == ["--max-time", "60"])
    );
}

#[test]
fn strengths_have_increasing_bounded_timeouts() {
    assert_eq!(Strength::Cheap.timeout(), Duration::from_secs(60));
    assert_eq!(Strength::Mid.timeout(), Duration::from_secs(180));
    assert_eq!(Strength::Frontier.timeout(), Duration::from_secs(600));
    let provider = ScriptedProvider::new(vec![Ok(support::reply(None))]);
    let resolution = resolve(&support::config(), &Role::Judge);
    call_role(&provider, &resolution, "test", "packet", json!({}), None).unwrap();
    assert_eq!(provider.requests()[0].timeout, resolution.timeout);
}

#[test]
fn pinned_model_role_uses_its_default_strength_timeout() {
    let config = ModelsConfig::from_config_json(Some(
        r#"{"models":{"roles":{"planner":"acme/pinned","judge":"acme/pinned"}}}"#,
    ))
    .unwrap();
    assert_eq!(
        resolve(&config, &Role::Planner).timeout,
        Strength::Frontier.timeout()
    );
    assert_eq!(
        resolve(&config, &Role::Judge).timeout,
        Strength::Cheap.timeout()
    );
    let config =
        ModelsConfig::from_config_json(Some(r#"{"models":{"roles":{"planner":"cheap"}}}"#))
            .unwrap();
    assert_eq!(
        resolve(&config, &Role::Planner).timeout,
        Strength::Cheap.timeout()
    );
}

#[test]
fn an_unknown_alternative_does_not_displace_an_unlisted_first_model() {
    struct PartialCatalogue(GatewayProvider);
    impl Provider for PartialCatalogue {
        fn lists(&self, model: &ModelId) -> Option<bool> {
            if model.as_str() == "acme/medium" {
                Some(false)
            } else {
                None
            }
        }
        fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
            self.0.send(request)
        }
    }
    let stub = stub::Stub::start(vec![stub::Response::json(200, support::completion())]);
    let provider = PartialCatalogue(
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap(),
    );
    let config = support::config();
    let resolution = resolve(&config, &Role::Reviewer("test".into()));
    let answer = call::call_with_fallback(
        &provider,
        &config,
        &resolution,
        call::FallbackCall {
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
    let body: serde_json::Value = serde_json::from_str(&stub.requests()[0].body).unwrap();
    assert_eq!(body["model"], "acme/medium");
}

#[test]
fn slow_fallback_log_does_not_record_a_switch_without_calling() {
    struct SlowLog(GatewayProvider);
    impl Provider for SlowLog {
        fn lists(&self, model: &ModelId) -> Option<bool> {
            self.0.lists(model)
        }
        fn lists_as_non_language(&self, model: &ModelId) -> bool {
            self.0.lists_as_non_language(model)
        }
        fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
            self.0.send(request)
        }
        fn send_with_deadline(
            &self,
            request: &ModelRequest,
            deadline: Instant,
        ) -> Result<ModelReply, ProviderError> {
            self.0.send_with_deadline(request, deadline)
        }
        fn scrub_value(&self, value: &serde_json::Value) -> serde_json::Value {
            if value["event"] == "model-fallback" {
                std::thread::sleep(Duration::from_millis(1500));
            }
            self.0.scrub_value(value)
        }
    }
    let stub = stub::Stub::with_catalogue(
        vec![
            stub::Response::text(404, "unavailable".into()),
            stub::Response::json(200, support::completion()),
        ],
        stub::Response::json(
            200,
            json!({"data":[{"id":"acme/medium"},{"id":"globex/medium"}]}),
        ),
    );
    let provider = SlowLog(
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap(),
    );
    let config = support::config();
    let mut resolution = resolve(&config, &Role::Reviewer("test".into()));
    resolution.timeout = Duration::from_secs(3);
    let (_dir, spend) = support::spend_path();
    let log = spend.with_file_name("log.jsonl");
    let deadline = Instant::now() + Duration::from_secs(4);
    let answer = call::call_with_fallback(
        &provider,
        &config,
        &resolution,
        call::FallbackCall {
            step: "review",
            packet: "data",
            schema: json!({}),
            spend: None,
            log: Some(&log),
            builder_family: None,
            reviewer_families: &[],
            deadline: Some(deadline),
        },
    );
    assert!(answer.reply.is_ok(), "{:?}", answer.reply);
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&requests[1].body).unwrap()["model"],
        "globex/medium"
    );
    let event: serde_json::Value =
        serde_json::from_str(std::fs::read_to_string(log).unwrap().trim()).unwrap();
    assert_eq!(event["event"], "model-fallback");
    assert_eq!(event["to"], "globex/medium");
}

#[test]
fn fallback_deadline_bounds_catalogue_discovery() {
    let stub = stub::Stub::with_catalogue(vec![], stub::Response::stall(Duration::from_secs(60)));
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    let config = support::config();
    let resolution = resolve(&config, &Role::Reviewer("test".into()));
    let start = Instant::now();
    let answer = call::call_with_fallback(
        &provider,
        &config,
        &resolution,
        call::FallbackCall {
            step: "review",
            packet: "data",
            schema: json!({}),
            spend: None,
            log: None,
            builder_family: None,
            reviewer_families: &[],
            deadline: Some(start + Duration::from_millis(200)),
        },
    );
    // Discovery without the deadline waits for the 60 s stall or the 10 s catalogue limit. The
    // bound is 25 times the 200 ms deadline and under both.
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    assert!(matches!(answer.reply, Err(ProviderError::Timeout { .. })));
    assert!(stub.requests().is_empty());
}

#[test]
fn stalled_gateway_call_is_refused_with_next_action() {
    // Only this loopback integration needs the optional system executable.
    if std::process::Command::new("curl")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let stub = stub::Stub::start(vec![stub::Response::stall(Duration::from_secs(2))]);
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    let mut request = support::request();
    request.timeout = Duration::from_millis(100);
    let started = Instant::now();
    let error = provider.send(&request).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(8));
    assert!(matches!(error, ProviderError::Timeout { .. }), "{error}");
    assert!(error.to_string().contains("0.1"), "{error}");
    for text in ["Retry once", "shorten", "harness"] {
        assert!(error.next_action().contains(text), "{error}");
    }
}

#[cfg(unix)]
#[test]
fn curl_timeout_names_both_limits_and_keeps_scrubbed_stderr() {
    let raw = support::secret();
    let (_dir, program) = support::fake_curl(&format!(
        "cat >/dev/null\nprintf '\\n  curl: (28) Connection timed out; peer echoed {raw}  \\nsecond line\\n' >&2\nexit 28"
    ));
    let provider = GatewayProvider::new(ApiKey::new(raw.clone()).unwrap(), "http://127.0.0.1/v1")
        .unwrap()
        .with_curl(&program);
    for seconds in [60, 180, 600] {
        let mut request = support::request();
        request.timeout = Duration::from_secs(seconds);
        let error = provider.send(&request).unwrap_err();
        let ProviderError::Timeout {
            call_limit,
            message,
            next,
        } = &error
        else {
            panic!("expected timeout error: {error}");
        };
        assert_eq!(*call_limit, Duration::from_secs(seconds));
        assert_eq!(
            message,
            &format!(
                "The AI Gateway request timed out (call limit {seconds} s; connect limit 10 s). curl: (28) Connection timed out; peer echoed <redacted>"
            )
        );
        assert!(next.starts_with("Check ADLC_AI_GATEWAY_URL and the network"));
        for text in ["Retry once", "shorten", "harness"] {
            assert!(next.contains(text), "{error}");
        }
        assert!(!format!("{error:?} {error}").contains(&raw));
    }
}

#[cfg(unix)]
#[test]
fn gateway_wall_clock_backstop_kills_curl_that_ignores_max_time() {
    let (_dir, program) = support::fake_curl("exec /bin/sleep 20");
    let provider = GatewayProvider::new(
        ApiKey::new(support::secret()).unwrap(),
        "http://127.0.0.1/v1",
    )
    .unwrap()
    .with_curl(&program);
    let mut request = support::request();
    request.timeout = Duration::from_millis(100);
    let started = Instant::now();
    let error = provider.send(&request).unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(12),
        "backstop took {:?}",
        started.elapsed()
    );
    assert!(matches!(error, ProviderError::Timeout { .. }), "{error}");
    assert!(error.to_string().contains("0.1"), "{error}");
    assert!(error.next_action().contains("harness"), "{error}");
}

#[cfg(unix)]
#[test]
fn overall_deadline_bounds_a_curl_process_that_ignores_max_time() {
    let (_dir, program) = support::fake_curl("exec /bin/sleep 20");
    let started = Instant::now();
    let provider = GatewayProvider::new(
        ApiKey::new(support::secret()).unwrap(),
        "http://127.0.0.1/v1",
    )
    .unwrap()
    .with_curl(&program)
    .with_deadline(started + Duration::from_millis(100));
    let error = provider.send(&support::request()).unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "deadline took {:?}",
        started.elapsed()
    );
    assert!(matches!(error, ProviderError::Timeout { .. }), "{error}");
}

#[test]
fn dispatch_discovery_stops_at_its_deadline_and_remembers_the_timeout() {
    let stub = stub::Stub::with_catalogue(vec![], stub::Response::stall(Duration::from_secs(60)));
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    let model = ModelId::parse(JEV).unwrap();
    let start = Instant::now();
    assert_eq!(
        provider.lists_for_dispatch(&model, start + Duration::from_millis(200)),
        None
    );
    // The bound is 25 times the 200 ms deadline, under the 10 s catalogue limit and the stall.
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(stub.catalogue_requests().len(), 1);
    // The event: the call ended at its deadline, so the gateway is marked as timed out for
    // dispatch. A later dispatch reads the cache and does not ask the stalled catalogue again.
    assert_eq!(
        provider.lists_for_dispatch(&model, Instant::now() + Duration::from_secs(30)),
        None
    );
    assert_eq!(stub.catalogue_requests().len(), 1);
}
