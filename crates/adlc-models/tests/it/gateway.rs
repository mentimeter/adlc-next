use crate::support;
use adlc_models::{
    stub::{Response, Stub},
    *,
};
use serde_json::{Value, json};
use std::io::Write;

#[test]
fn catalogue_skips_malformed_ids_without_hiding_jev() {
    let stub = Stub::with_catalogue(
        vec![],
        Response::json(200, json!({"data":[{"id":"malformed"},{"id":JEV}]})),
    );
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    assert_eq!(
        provider.catalogue().unwrap(),
        std::collections::BTreeSet::from([JEV.to_string()])
    );
    assert_eq!(provider.lists(&ModelId::parse(JEV).unwrap()), Some(true));
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn catalogue_rejects_invalid_structure() {
    for body in [
        json!({}),
        json!({"data":null}),
        json!({"data":{}}),
        json!({"data":[{"notId":true}]}),
        json!({"data":[{"id":42}]}),
        json!({"data":[null]}),
    ] {
        let stub = Stub::with_catalogue(vec![], Response::json(200, body));
        let provider =
            GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
        assert!(matches!(
            provider.catalogue(),
            Err(ProviderError::Transport { .. })
        ));
        assert_eq!(stub.catalogue_requests().len(), 1);
    }
}

#[test]
fn catalogue_get_shares_post_transport_without_a_body_or_argv_secret() {
    let raw = support::secret();
    let key = ApiKey::new(raw.clone()).unwrap();
    let timeout = std::time::Duration::from_secs(10);
    let post = gateway::build_curl_request_with_timeout(
        &key,
        "http://127.0.0.1:12345/v1",
        &json!({}),
        timeout,
    )
    .unwrap();
    let get =
        gateway::build_curl_get(&key, "http://127.0.0.1:12345/v1", "models", timeout).unwrap();
    let mut expected = post.argv().to_vec();
    let method = expected.iter().position(|arg| arg == "POST").unwrap();
    expected[method] = "GET".into();
    let url = expected
        .iter()
        .position(|arg| arg.ends_with("/chat/completions"))
        .unwrap();
    expected[url] = "http://127.0.0.1:12345/v1/models".into();
    assert_eq!(get.argv(), expected);
    assert!(!get.argv().iter().any(|arg| arg.contains(&raw)));
    assert_eq!(
        get.stdin_config(),
        format!("header = \"Authorization: Bearer {raw}\"\n")
    );
    assert!(!get.stdin_config().contains("data-binary"));
}

#[test]
fn curl_removes_the_judge_key_from_its_environment() {
    let key = ApiKey::new(support::secret()).unwrap();
    let request =
        gateway::build_curl_request(&key, "http://127.0.0.1:12345/v1", &json!({})).unwrap();
    let command = request.command("curl");
    assert!(
        command
            .get_envs()
            .any(|(name, value)| name == "ADLC_JUDGE_API_KEY" && value.is_none())
    );
}

#[test]
fn curl_keeps_key_and_body_in_stdin_not_argv() {
    let raw = support::secret();
    let key = ApiKey::new(raw.clone()).unwrap();
    let request = gateway::build_curl_request(
        &key,
        "http://127.0.0.1:12345/v1",
        &json!({"packet":"private packet"}),
    )
    .unwrap();
    assert_eq!(request.argv()[0], "--disable");
    assert!(
        request
            .argv()
            .iter()
            .all(|arg| !arg.contains(&raw) && !arg.contains("private packet"))
    );
    assert!(
        request
            .stdin_config()
            .contains(&format!("header = \"Authorization: Bearer {raw}\""))
    );
    assert!(
        request
            .argv()
            .windows(2)
            .any(|args| args == ["--config", "-"])
    );
    assert!(
        request
            .argv()
            .windows(2)
            .any(|args| args == ["--noproxy", "*"])
    );
    assert!(
        request
            .argv()
            .windows(2)
            .any(|args| args == ["--proto", "=http,https"])
    );
    assert!(!request.argv().iter().any(|arg| matches!(
        arg.as_str(),
        "-v" | "--verbose"
            | "--trace"
            | "--trace-ascii"
            | "--trace-config"
            | "--libcurl"
            | "-k"
            | "--insecure"
            | "-L"
            | "--location"
            | "--fail"
            | "--fail-with-body"
    )));
    let command = request.command("curl");
    assert!(
        command
            .get_envs()
            .any(|(name, value)| name == ApiKey::ENV && value.is_none())
    );
    assert!(
        command
            .get_envs()
            .any(|(name, value)| name == "SSLKEYLOGFILE" && value.is_none())
    );
    let https = gateway::build_curl_request(&key, "https://example.test/v1", &json!({})).unwrap();
    assert!(
        https
            .argv()
            .windows(2)
            .any(|args| args == ["--proto", "=https"])
    );
}

#[test]
fn gateway_redirect_is_not_followed() {
    let destination = Stub::start(vec![]);
    let stub = Stub::start(vec![Response::raw(format!(
        "HTTP/1.1 307 Temporary Redirect\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        destination.url()
    ))]);
    let raw = support::secret();
    let provider = GatewayProvider::new(ApiKey::new(raw.clone()).unwrap(), &stub.url()).unwrap();
    let result = provider.send(&support::request());
    assert!(
        destination.requests().is_empty(),
        "redirect target received a request"
    );
    assert!(matches!(
        result,
        Err(ProviderError::Http { status: 307, .. })
    ));
    assert_eq!(stub.requests().len(), 1);
    assert_eq!(
        stub.requests()[0].headers["authorization"],
        format!("Bearer {raw}")
    );
}

#[test]
fn curl_401_does_not_trace_authorization_to_stderr() {
    let raw = support::secret();
    let stub = Stub::start(vec![Response::text(401, format!("Rejected Bearer {raw}"))]);
    let key = ApiKey::new(raw.clone()).unwrap();
    let request =
        gateway::build_curl_request(&key, &stub.url(), &json!({"packet":"ping"})).unwrap();
    let mut child = request.command("curl").spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.stdin_config().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "curl must return 401 bodies without --fail"
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains(&raw));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(&raw),
        "positive control: the stub echoed the key only in its body"
    );
    assert_eq!(
        stub.requests()[0].headers["authorization"],
        format!("Bearer {raw}")
    );
}

#[test]
fn oversized_escaped_config_names_the_packet_fix_before_spawning() {
    let key = ApiKey::new(support::secret()).unwrap();
    // JSON plus curl escaping expands a 3 MiB packet beyond curl's line limit.
    let body = json!({"packet":"\\".repeat(3 * 1024 * 1024)});
    let error = match gateway::build_curl_request(&key, "http://127.0.0.1/v1", &body) {
        Ok(_) => panic!("oversized escaped config accepted"),
        Err(error) => error,
    };
    assert!(matches!(error, ProviderError::Transport { .. }));
    assert!(
        error.next_action().contains("Shorten the packet"),
        "{error}"
    );
    assert!(!error.next_action().contains("network"), "{error}");
}

#[test]
fn curl_config_escapes_quotes_backslashes_and_controls_in_body() {
    let key = ApiKey::new(support::secret()).unwrap();
    let request = gateway::build_curl_request(
        &key,
        "http://127.0.0.1/v1",
        &json!({"packet":"quote \" and slash \\ \n\t\r"}),
    )
    .unwrap();
    assert!(
        request
            .stdin_config()
            .contains(r#"data-binary = "{\"packet\":\"quote \\\" and slash \\\\ \\n\\t\\r\"}""#)
    );
    assert_eq!(request.stdin_config().lines().count(), 2);
}

#[test]
fn unsafe_key_characters_are_refused_without_echoing_the_key() {
    for suffix in ["\"", "\\", "\n", "\r", "\t", " ", "\u{7f}"] {
        // Unsafe characters inside the key remain forbidden after outer trim.
        let raw = format!("{}{suffix}tail", support::secret());
        let error =
            match GatewayProvider::new(ApiKey::new(raw.clone()).unwrap(), "http://127.0.0.1/v1") {
                Ok(_) => panic!("unsafe key accepted"),
                Err(error) => error,
            };
        assert!(error.to_string().contains(ApiKey::ENV));
        assert!(error.to_string().contains("whitespace"));
        assert!(!format!("{error:?} {error}").contains(&raw));
    }
}

#[test]
fn gateway_packet_survives_curl_config_escaping() {
    let stub = Stub::start(vec![Response::json(200, support::completion())]);
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    let mut request = support::request();
    request.packet = "quote \" backslash \\ newline\n tab\t carriage\r".into();
    provider.send(&request).unwrap();
    let sent: Value = serde_json::from_str(&stub.requests()[0].body).unwrap();
    assert_eq!(sent["messages"][1]["content"], request.packet);
}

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
    if let Ok(mode) = std::env::var("ADLC_TEST_GATEWAY_PRIVACY_CHILD") {
        let provider = GatewayProvider::from_env();
        if mode == "invalid" {
            assert!(provider.is_err());
        } else {
            provider.unwrap().send(&support::request()).unwrap();
        }
        return;
    }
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
    assert!(body.get("providerOptions").is_none());
    assert_eq!(
        body["response_format"]["json_schema"]["schema"],
        support::request().schema
    );

    // Both the successful call and a rejected call carry the restrictions.
    let stub = Stub::start(vec![
        Response::json(200, support::completion()),
        Response::text(400, "no eligible providers".into()),
    ]);
    let provider = GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url())
        .unwrap()
        .with_privacy()
        .unwrap();
    assert!(provider.send(&support::request()).is_ok());
    assert!(matches!(
        provider.send(&support::request()),
        Err(ProviderError::Http { status: 400, .. })
    ));
    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    for request in requests {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        assert_eq!(
            body["providerOptions"],
            json!({"gateway": {
                "zeroDataRetention": true,
                "disallowPromptTraining": true
            }})
        );
    }
    for base in [
        "https://example.test/v1",
        "https://ai-gateway.vercel.sh.evil.test/v1",
        "https://ai-gateway.vercel.sh/other",
    ] {
        let provider = GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), base).unwrap();
        assert!(provider.with_privacy().is_err(), "{base}");
    }
    let provider = GatewayProvider::new(
        ApiKey::new(support::secret()).unwrap(),
        "https://ai-gateway.vercel.sh/v1",
    )
    .unwrap();
    assert!(provider.with_privacy().is_ok());

    // Exercise the launch environment in separate processes, without mutating this test's environment.
    let stub = Stub::start(vec![
        Response::json(200, support::completion()),
        Response::json(200, support::completion()),
        Response::json(200, support::completion()),
    ]);
    for (value, base, mode) in [
        (None, stub.url(), "send"),
        (Some(""), stub.url(), "send"),
        (Some("1"), stub.url(), "send"),
        (Some("true"), stub.url(), "invalid"),
        (Some("1"), "https://example.test/v1".to_string(), "invalid"),
    ] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "gateway::gateway_sends_typed_request_and_reads_usage_and_cost",
                "--nocapture",
            ])
            .env("ADLC_TEST_GATEWAY_PRIVACY_CHILD", mode)
            .env("AI_GATEWAY_API_KEY", support::secret())
            .env("ADLC_AI_GATEWAY_URL", base)
            .env_remove("ADLC_CURL");
        if let Some(value) = value {
            child.env("ADLC_AI_GATEWAY_PRIVACY", value);
        } else {
            child.env_remove("ADLC_AI_GATEWAY_PRIVACY");
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
    }
    let requests = stub.requests();
    assert_eq!(requests.len(), 3);
    for (index, request) in requests.iter().enumerate() {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        assert_eq!(
            body["providerOptions"]["gateway"]["zeroDataRetention"] == true,
            index == 2
        );
        assert_eq!(
            body["providerOptions"]["gateway"]["disallowPromptTraining"] == true,
            index == 2
        );
    }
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
