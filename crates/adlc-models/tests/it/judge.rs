use crate::support;
use adlc_models::{
    stub::{Response, Stub},
    *,
};
use serde_json::{Value, json};

fn jev() -> ModelId {
    ModelId::parse(JEV).unwrap()
}

fn ask(
    provider: &dyn Provider,
    cfg: &ModelsConfig,
    spend: Option<&std::path::Path>,
) -> JudgeAnswer {
    call_judge(
        provider,
        cfg,
        "signals",
        "Synthetic packet",
        json!({"type":"object"}),
        spend,
        &|answer| answer.get("answer").is_some_and(Value::is_string),
    )
}

fn provider(stub: &Stub) -> GatewayProvider {
    GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap()
}

#[test]
fn unlisted_only_cheap_judge_is_called_when_no_alternative_is_listed() {
    let cfg = support::config();
    let stub = Stub::with_catalogue(
        vec![Response::json(200, support::completion())],
        Response::json(200, json!({"data":[]})),
    );
    let answer = ask(&provider(&stub), &cfg, None);
    assert!(answer.reply.is_ok());
    assert_eq!(answer.model.as_str(), "acme/small");
    assert_eq!(stub.requests().len(), 1);
}

#[test]
fn non_language_jev_uses_the_next_listed_cheap_model() {
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"cheap":["acme/small","globex/small"]}}}"#,
    ))
    .unwrap();
    let stub = Stub::with_catalogue(
        vec![Response::json(200, support::completion())],
        Response::json(
            200,
            json!({"data":[{"id":JEV,"type":"embedding"},{"id":"globex/small"}]}),
        ),
    );
    let (_dir, spend) = support::spend_path();
    let answer = ask(&provider(&stub), &cfg, Some(&spend));
    assert!(answer.reply.is_ok());
    assert_eq!(answer.model.as_str(), "globex/small");
    assert_eq!(stub.requests().len(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(&stub.requests()[0].body).unwrap()["model"],
        "globex/small"
    );
}

#[test]
fn judge_discovery_respects_the_provider_deadline() {
    use std::time::{Duration, Instant};
    struct SlowDiscovery {
        provider: GatewayProvider,
        deadline: Instant,
    }
    impl Provider for SlowDiscovery {
        fn deadline(&self) -> Option<Instant> {
            Some(self.deadline)
        }
        fn lists(&self, _: &ModelId) -> Option<bool> {
            std::thread::sleep(Duration::from_secs(30));
            None
        }
        fn lists_with_deadline(&self, model: &ModelId, deadline: Instant) -> Option<bool> {
            self.provider.lists_with_deadline(model, deadline)
        }
        fn lists_as_non_language_with_deadline(&self, model: &ModelId, deadline: Instant) -> bool {
            self.provider
                .lists_as_non_language_with_deadline(model, deadline)
        }
        fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
            self.provider.send(request)
        }
        fn send_with_deadline(
            &self,
            request: &ModelRequest,
            deadline: Instant,
        ) -> Result<ModelReply, ProviderError> {
            self.provider.send_with_deadline(request, deadline)
        }
    }
    let stub = Stub::with_catalogue(vec![], Response::stall(Duration::from_secs(60)));
    let start = Instant::now();
    let provider = SlowDiscovery {
        provider: provider(&stub),
        deadline: start + Duration::from_millis(200),
    };
    let answer = ask(&provider, &support::config(), None);
    assert!(matches!(answer.reply, Err(ProviderError::Timeout { .. })));
    // Discovery without the deadline waits for the 10 s catalogue limit, the 30 s slow lists or
    // the 60 s stall. The bound is 25 times the 200 ms deadline and under all three.
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    assert!(stub.requests().is_empty());
}

#[test]
fn fallback_source_judge_does_not_retry_without_a_full_call_budget() {
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"cheap":["acme/small","globex/small"]}}}"#,
    ))
    .unwrap();
    let stub = Stub::with_catalogue(
        vec![
            Response::stall(std::time::Duration::from_secs(2)),
            Response::json(200, support::completion()),
        ],
        Response::json(
            200,
            json!({"data":[{"id":"acme/small"},{"id":"globex/small"}]}),
        ),
    );
    let provider = provider(&stub)
        .with_deadline(std::time::Instant::now() + std::time::Duration::from_secs(61));
    let answer = ask(&provider, &cfg, None);
    assert!(answer.reply.is_err());
    assert_eq!(stub.requests().len(), 1);
}

#[test]
fn unpinned_cheap_judge_retries_the_next_strength_model() {
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"cheap":["acme/small","globex/small"]}}}"#,
    ))
    .unwrap();
    let stub = Stub::with_catalogue(
        vec![
            Response::text(404, "unavailable".into()),
            Response::json(200, support::completion()),
        ],
        Response::json(
            200,
            json!({"data":[{"id":"acme/small"},{"id":"globex/small"}]}),
        ),
    );
    let (_dir, spend) = support::spend_path();
    let answer = ask(&provider(&stub), &cfg, Some(&spend));
    assert!(answer.reply.is_ok());
    assert_eq!(answer.model.as_str(), "globex/small");
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(&requests[1].body).unwrap()["model"],
        "globex/small"
    );
    let log = std::fs::read_to_string(spend.with_file_name("log.jsonl")).unwrap();
    assert!(
        log.contains("model-fallback") && log.contains("HTTP 404"),
        "{log}"
    );
}

#[test]
fn uses_jev_when_listed_without_effort_at_cheap_timeout() {
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"effort":{"cheap":"low","frontier":"high"},"roles":{"judge":{"strength":"frontier","effort":"custom"}}}}"#,
    ))
    .unwrap();
    let provider =
        ScriptedProvider::new(vec![Ok(support::reply(Some(0.01)))]).with_catalogue(vec![jev()]);
    let answer = ask(&provider, &cfg, None);
    assert!(answer.reply.is_ok());
    assert_eq!(answer.model, jev());
    assert_eq!(answer.source, JudgeSource::Jev);
    assert!(answer.note.is_none());
    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].model, jev());
    assert_eq!(requests[0].effort, None);
    assert_eq!(requests[0].timeout, Strength::Cheap.timeout());
}

#[test]
fn falls_back_when_missing_or_catalogue_unknown() {
    for catalogue in [None, Some(vec![])] {
        let mut provider = ScriptedProvider::new(vec![Ok(support::reply(None))]);
        let reason = if let Some(catalogue) = catalogue {
            provider = provider.with_catalogue(catalogue);
            "not listed"
        } else {
            "unknown"
        };
        let answer = ask(&provider, &support::config(), None);
        assert!(answer.reply.is_ok());
        assert_eq!(answer.source, JudgeSource::Fallback);
        assert_eq!(answer.model.as_str(), "acme/small");
        assert!(answer.note.unwrap().contains(reason));
        let requests = provider.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].model.as_str(), "acme/small");
        assert_eq!(requests[0].timeout, Strength::Cheap.timeout());
    }
}

#[test]
fn preferred_failure_skips_unlisted_cheap_model_before_fallback_call() {
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"strengths":{"cheap":["acme/small","globex/small"]}}}"#,
    ))
    .unwrap();
    let stub = Stub::with_catalogue(
        vec![
            Response::text(404, "unavailable".into()),
            Response::json(200, support::completion()),
        ],
        Response::json(200, json!({"data":[{"id":JEV},{"id":"globex/small"}]})),
    );
    let (_dir, spend) = support::spend_path();
    let answer = ask(&provider(&stub), &cfg, Some(&spend));
    assert!(answer.reply.is_ok());
    assert_eq!(answer.model.as_str(), "globex/small");
    assert_eq!(stub.requests().len(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(&stub.requests()[1].body).unwrap()["model"],
        "globex/small"
    );
}

#[test]
fn preferred_judge_failure_records_the_model_switch() {
    let stub = Stub::with_catalogue(
        vec![
            Response::text(404, "unavailable".into()),
            Response::json(200, support::completion()),
        ],
        Response::json(200, json!({"data":[{"id":JEV},{"id":"acme/small"}]})),
    );
    let (_dir, spend) = support::spend_path();
    let answer = ask(&provider(&stub), &support::config(), Some(&spend));
    assert!(answer.reply.is_ok());
    let event: Value = serde_json::from_str(
        std::fs::read_to_string(spend.with_file_name("log.jsonl"))
            .unwrap()
            .trim(),
    )
    .unwrap();
    assert_eq!(event["event"], "model-fallback");
    assert_eq!(event["role"], "judge");
    assert_eq!(event["from"], JEV);
    assert_eq!(event["to"], "acme/small");
    assert!(event["reason"].as_str().unwrap().contains("HTTP 404"));
}

#[test]
fn falls_back_once_on_jev_decision_model_400() {
    let stub = Stub::with_catalogue(
        vec![
            Response::json(
                400,
                json!({"error":{"message":format!("Model '{JEV}' is a decision model, not a language model. Use the decision generation API instead.")}}),
            ),
            Response::json(200, support::completion()),
        ],
        Response::json(200, json!({"data":[{"id":JEV}]})),
    );
    let answer = ask(&provider(&stub), &support::config(), None);
    assert!(answer.reply.is_ok());
    assert_eq!(answer.model.as_str(), "acme/small");
    assert_eq!(answer.source, JudgeSource::Fallback);
    let note = answer.note.unwrap();
    assert!(note.contains("HTTP 400"), "{note}");
    assert!(note.contains("decision model"), "{note}");
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(&requests[0].body).unwrap()["model"],
        JEV
    );
    assert_eq!(
        serde_json::from_str::<Value>(&requests[1].body).unwrap()["model"],
        "acme/small"
    );
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn unusable_jev_reply_records_both_billed_models() {
    let mut unusable = support::reply(Some(0.01));
    unusable.answer = json!({"wrong":true});
    let provider = ScriptedProvider::new(vec![Ok(unusable), Ok(support::reply(Some(0.02)))])
        .with_catalogue(vec![jev()]);
    let (_dir, path) = support::spend_path();
    let answer = ask(&provider, &support::config(), Some(&path));
    assert!(answer.reply.is_ok());
    assert_eq!(answer.source, JudgeSource::Fallback);
    assert_eq!(answer.model.as_str(), "acme/small");
    assert!(answer.note.unwrap().contains("unusable reply"));
    let entries: Vec<Value> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["model"], JEV);
    assert_eq!(entries[1]["model"], answer.model.as_str());
    assert_eq!(summary(&path).unwrap().run.calls, 2);
    assert_eq!(summary(&path).unwrap().run.cost_usd, 0.03);
}

#[test]
fn malformed_billed_jev_reply_falls_back_and_records_unknown_usage() {
    let provider = ScriptedProvider::new(vec![
        Err(ProviderError::BadReply {
            message: "Malformed completion.".into(),
            usage: None,
            next: "Use the requested schema.",
        }),
        Ok(support::reply(None)),
    ])
    .with_catalogue(vec![jev()]);
    let (_dir, path) = support::spend_path();
    let answer = ask(&provider, &support::config(), Some(&path));
    assert!(answer.reply.is_ok());
    assert_eq!(answer.source, JudgeSource::Fallback);
    let entries: Vec<Value> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["model"], JEV);
    assert_eq!(entries[0]["cost_usd"], Value::Null);
    assert_eq!(entries[1]["model"], "acme/small");
}

#[test]
fn catalogue_success_and_failure_are_cached_per_base_across_instances() {
    for (status, body, expected) in [
        (200, json!({"data":[{"id":JEV}]}), Some(true)),
        (503, json!({"error":"unavailable"}), None),
        (200, json!({"data":[{"notId":true}]}), None),
    ] {
        let stub = Stub::with_catalogue(vec![], Response::json(status, body));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let stub = &stub;
                scope.spawn(move || assert_eq!(provider(stub).lists(&jev()), expected));
            }
        });
        assert_eq!(provider(&stub).lists(&jev()), expected);
        assert_eq!(stub.catalogue_requests().len(), 1);
        assert!(stub.requests().is_empty());
    }
}

#[test]
fn fallback_notes_name_the_default_judge_model_in_plain_words() {
    let unknown = ScriptedProvider::new(vec![]);
    let (_, source, note) = judge_source(&support::config(), &unknown);
    assert_eq!(source, JudgeSource::Fallback);
    assert_eq!(
        note.unwrap(),
        format!(
            "Whether the gateway lists the default judge model ({JEV}) is unknown (no key or catalogue unavailable); fallback acme/small answers."
        )
    );
    let unlisted = ScriptedProvider::new(vec![]).with_catalogue(vec![]);
    let (_, source, note) = judge_source(&support::config(), &unlisted);
    assert_eq!(source, JudgeSource::Fallback);
    assert_eq!(
        note.unwrap(),
        format!(
            "The default judge model ({JEV}) is not listed by the gateway; fallback acme/small answers."
        )
    );
}

#[test]
fn catalogue_errors_skip_jev_and_preserve_the_queued_completion() {
    let stub = Stub::start(vec![Response::json(200, support::completion())]);
    let answer = ask(&provider(&stub), &support::config(), None);
    assert!(answer.reply.is_ok());
    assert_eq!(answer.source, JudgeSource::Fallback);
    assert!(answer.note.unwrap().contains("unknown"));
    assert_eq!(stub.requests().len(), 1);
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn pinned_judge_skips_catalogue_jev_and_fallback_even_on_failure() {
    let cfg = ModelsConfig::from_config_json(Some(
        r#"{"models":{"roles":{"judge":{"model":"acme/pinned","effort":"high"}}}}"#,
    ))
    .unwrap();
    let stub = Stub::with_catalogue(
        vec![Response::json(400, json!({"error":"synthetic failure"}))],
        Response::json(200, json!({"data":[{"id":JEV}]})),
    );
    let provider = provider(&stub);
    let (model, source, note) = judge_source(&cfg, &provider);
    assert_eq!(model.as_str(), "acme/pinned");
    assert_eq!(source, JudgeSource::Pinned);
    assert!(note.is_none());
    let answer = ask(&provider, &cfg, None);
    assert!(matches!(
        answer.reply,
        Err(ProviderError::Http { status: 400, .. })
    ));
    assert_eq!(answer.model.as_str(), "acme/pinned");
    assert_eq!(answer.source, JudgeSource::Pinned);
    assert!(stub.catalogue_requests().is_empty());
    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "acme/pinned");
    assert_eq!(body["reasoning_effort"], "high");
}

#[test]
fn judge_source_only_discovers_and_does_not_call_a_model() {
    let provider = ScriptedProvider::new(vec![]).with_catalogue(vec![jev()]);
    let (model, source, note) = judge_source(&support::config(), &provider);
    assert_eq!(model, jev());
    assert_eq!(source.as_str(), "jev");
    assert!(note.is_none());
    assert!(provider.requests().is_empty());
}

#[test]
fn fallback_failure_is_returned_without_a_third_call() {
    let provider =
        ScriptedProvider::new(vec![Err(ProviderError::NoKey), Err(ProviderError::NoKey)])
            .with_catalogue(vec![jev()]);
    let answer = ask(&provider, &support::config(), None);
    assert!(matches!(answer.reply, Err(ProviderError::NoKey)));
    assert_eq!(answer.source, JudgeSource::Fallback);
    assert_eq!(provider.requests().len(), 2);
}

#[test]
fn spend_failure_preserves_paid_jev_result_without_another_call() {
    let provider =
        ScriptedProvider::new(vec![Ok(support::reply(Some(0.01)))]).with_catalogue(vec![jev()]);
    let (_dir, path) = support::spend_path();
    std::fs::create_dir(&path).unwrap();
    let answer = ask(&provider, &support::config(), Some(&path));
    assert!(matches!(answer.reply, Err(ProviderError::Spend { .. })));
    assert_eq!(answer.source, JudgeSource::Jev);
    assert_eq!(provider.requests().len(), 1);
}

#[test]
fn debug_judge_keeps_its_resolved_model_without_catalogue_discovery() {
    let stub = Stub::with_catalogue(
        vec![Response::json(200, support::completion())],
        Response::json(200, json!({"data":[{"id":JEV}]})),
    );
    let call = call::DebugCall::parse(
        &["provider", "--role", "judge", "Synthetic packet"].map(String::from),
    )
    .unwrap();
    let (output, event) = call.invoke(&support::config(), &provider(&stub), None);
    assert_eq!(output["ok"], true);
    assert_eq!(event["request"]["model"], "acme/small");
    assert_eq!(stub.requests().len(), 1);
    assert!(stub.catalogue_requests().is_empty());
}

#[test]
fn catalogue_errors_scrub_encoded_keys_before_caching() {
    let raw = support::secret();
    let escaped: String = raw
        .chars()
        .map(|c| format!("\\u{:04x}", c as u32))
        .collect();
    let stub = Stub::with_catalogue(
        vec![],
        Response::text(401, format!("{{\"error\":\"{escaped}\"}}")),
    );
    let provider = GatewayProvider::new(ApiKey::new(raw.clone()).unwrap(), &stub.url()).unwrap();
    for _ in 0..2 {
        let error = provider.catalogue().unwrap_err();
        let public = format!("{error:?} {error}");
        assert!(!public.contains(&raw));
        assert!(!public.contains(&escaped));
        assert!(public.contains("<redacted>"), "{public}");
    }
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn skips_a_catalogued_decision_model_without_a_failed_call_or_note() {
    let decision = ModelId::parse("example/decision-model").unwrap();
    let fallback = resolve(&support::config(), &Role::Judge).model;
    let stub = Stub::with_catalogue(
        vec![Response::json(200, support::completion())],
        Response::json(
            200,
            json!({"data":[{"id":decision.as_str(),"type":"evaluation"}]}),
        ),
    );
    // Give the built-in preference a synthetic catalogue and wire id.
    struct CatalogueFixture {
        gateway: GatewayProvider,
        decision: ModelId,
        fallback: ModelId,
    }
    impl Provider for CatalogueFixture {
        fn lists(&self, _: &ModelId) -> Option<bool> {
            self.gateway.lists(&self.decision)
        }
        fn lists_as_non_language(&self, _: &ModelId) -> bool {
            self.gateway.lists_as_non_language(&self.decision)
        }
        fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
            let mut request = request.clone();
            if request.model != self.fallback {
                request.model = self.decision.clone();
            }
            self.gateway.send(&request)
        }
    }
    let provider = CatalogueFixture {
        gateway: provider(&stub),
        decision,
        fallback,
    };
    let answer = ask(&provider, &support::config(), None);
    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(&requests[0].body).unwrap()["model"],
        provider.fallback.as_str(),
        "the only chat request must go to the language fallback"
    );
    assert!(answer.reply.is_ok());
    assert_eq!(answer.source, JudgeSource::Fallback);
    assert!(answer.note.is_none());
    assert_eq!(stub.catalogue_requests().len(), 1);
}
