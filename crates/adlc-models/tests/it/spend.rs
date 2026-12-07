use crate::support;
use adlc_models::*;
use serde_json::json;

#[test]
fn truncated_success_counts_with_unknown_cost() {
    let stub = stub::Stub::start(vec![stub::Response::raw(
        "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\nabc".into(),
    )]);
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    let (_dir, path) = support::spend_path();
    let error = call_role(
        &provider,
        &resolve(&support::config(), &Role::Judge),
        "review",
        "packet",
        json!({}),
        Some(&path),
    )
    .unwrap_err();
    assert!(
        matches!(error, ProviderError::BadReply { usage: None, .. }),
        "{error}"
    );
    let totals = summary(&path).unwrap();
    assert_eq!(totals.run.calls, 1);
    assert_eq!(totals.run.tokens_in, 0);
    assert_eq!(totals.run.tokens_out, 0);
    assert!(!totals.run.cost_complete);
    assert!(!totals.by_step["review"].cost_complete);
    assert_eq!(stub.requests().len(), 1);
}

#[test]
fn spend_error_keeps_io_and_unusable_reply_causes() {
    let raw = support::secret();
    let mut completion = support::completion();
    completion["choices"][0]["message"]["content"] = serde_json::Value::Null;
    completion["id"] = json!(raw);
    let stub = stub::Stub::start(vec![stub::Response::json(200, completion)]);
    let provider = GatewayProvider::new(ApiKey::new(raw.clone()).unwrap(), &stub.url()).unwrap();
    let (_dir, path) = support::spend_path();
    std::fs::create_dir(&path).unwrap();
    let cause = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .unwrap_err()
        .to_string();
    let error = call_role(
        &provider,
        &resolve(&support::config(), &Role::Judge),
        "review",
        "packet",
        json!({}),
        Some(&path),
    )
    .unwrap_err();
    let message = error.to_string();
    assert!(message.contains(&cause), "{message}");
    assert!(message.contains("no JSON message content"), "{message}");
    assert!(!message.contains("Retry with a model"), "{message}");
    assert!(!format!("{error:?} {error}").contains(&raw));
    assert_eq!(stub.requests().len(), 1);
}

#[test]
fn error_next_actions() {
    let provider = ScriptedProvider::new(vec![Ok(support::reply(Some(0.1)))]);
    let error = call_role(
        &provider,
        &resolve(&support::config(), &Role::Builder),
        "build",
        "packet",
        json!({}),
        None,
    )
    .unwrap_err();
    assert!(matches!(error, ProviderError::HarnessRole));
    let harness_next = error.next_action();
    let message = error.to_string();
    assert!(message.contains("harness"), "{message}");
    assert!(
        !message.contains("Retry") && !message.contains("Gateway"),
        "{message}"
    );
    assert!(provider.requests().is_empty());

    // A directory is an unwritable file target on every platform, even as root.
    let (_dir, path) = support::spend_path();
    std::fs::create_dir(&path).unwrap();
    let error = call_role(
        &provider,
        &resolve(&support::config(), &Role::Judge),
        "review",
        "packet",
        json!({}),
        Some(&path),
    )
    .unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("writable") && message.contains("Do not retry"),
        "{message}"
    );
    assert!(
        !message.contains("model") && !message.contains("Gateway"),
        "{message}"
    );
    assert_eq!(
        [harness_next, error.next_action()],
        [
            "Dispatch this role through the harness.",
            "Make the run folder writable and save the paid reply. Do not repeat the provider call.",
        ]
    );
    let ProviderError::Spend { result, .. } = error else {
        panic!("expected spend error");
    };
    let reply = result.unwrap();
    assert_eq!(reply.answer, json!({"answer":"pong"}));
    assert_eq!(reply.usage.cost_usd, Some(0.1));
    assert_eq!(provider.requests().len(), 1);
}

#[test]
fn billed_reply_with_unusable_content_still_counts() {
    let mut completion = support::completion();
    completion["choices"][0]["message"]["content"] = serde_json::Value::Null;
    let stub = stub::Stub::start(vec![stub::Response::json(200, completion)]);
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    let (_dir, path) = support::spend_path();
    assert!(
        call_role(
            &provider,
            &resolve(&support::config(), &Role::Judge),
            "review",
            "packet",
            json!({}),
            Some(&path)
        )
        .is_err()
    );
    let totals = summary(&path).unwrap();
    assert_eq!(totals.run.calls, 1);
    assert_eq!(totals.run.tokens_in, 10);
    assert_eq!(totals.run.tokens_out, 4);
    assert_eq!(totals.run.cost_usd, 0.02);
    assert_eq!(totals.by_step["review"].calls, 1);
}

#[test]
fn oversized_success_counts_with_unknown_cost() {
    let stub = stub::Stub::start(vec![stub::Response::text(
        200,
        "x".repeat(2 * 1024 * 1024 + 1),
    )]);
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    let (_dir, path) = support::spend_path();
    let error = call_role(
        &provider,
        &resolve(&support::config(), &Role::Judge),
        "review",
        "packet",
        json!({}),
        Some(&path),
    )
    .unwrap_err();
    let totals = summary(&path).unwrap();
    assert_eq!(totals.run.calls, 1);
    assert_eq!(totals.run.tokens_in, 0);
    assert_eq!(totals.run.tokens_out, 0);
    assert!(!totals.run.cost_complete);
    assert!(!totals.by_step["review"].cost_complete);
    assert!(matches!(error, ProviderError::BadReply { usage: None, .. }));
    assert_eq!(stub.requests().len(), 1);
}

#[test]
fn non_json_success_counts_with_unknown_cost() {
    let stub = stub::Stub::start(vec![stub::Response::text(200, "not JSON".into())]);
    let provider =
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap();
    let (_dir, path) = support::spend_path();
    assert!(
        call_role(
            &provider,
            &resolve(&support::config(), &Role::Judge),
            "review",
            "packet",
            json!({}),
            Some(&path)
        )
        .is_err()
    );
    let totals = summary(&path).unwrap();
    assert_eq!(totals.run.calls, 1);
    assert_eq!(totals.run.tokens_in, 0);
    assert_eq!(totals.run.tokens_out, 0);
    assert!(!totals.run.cost_complete);
    assert!(!totals.by_step["review"].cost_complete);
}

#[test]
fn spend_is_summed_per_step_and_run() {
    let (_dir, path) = support::spend_path();
    let provider = ScriptedProvider::new(vec![
        Ok(support::reply(Some(0.1))),
        Ok(support::reply(Some(0.2))),
        Ok(support::reply(None)),
    ]);
    let r = resolve(&support::config(), &Role::Judge);
    for step in ["signals", "review", "review"] {
        call_role(
            &provider,
            &r,
            step,
            "packet",
            json!({"type":"object"}),
            Some(&path),
        )
        .unwrap();
    }
    let totals = summary(&path).unwrap();
    assert_eq!(totals.run.calls, 3);
    assert_eq!(totals.run.tokens_in, 30);
    assert_eq!(totals.run.tokens_out, 12);
    assert!((totals.run.cost_usd - 0.3).abs() < 1e-10);
    assert!(!totals.run.cost_complete);
    assert_eq!(totals.by_step["signals"].calls, 1);
    assert_eq!(totals.by_step["signals"].tokens_in, 10);
    assert_eq!(totals.by_step["signals"].cost_usd, 0.1);
    assert!(totals.by_step["signals"].cost_complete);
    assert_eq!(totals.by_step["review"].calls, 2);
    assert_eq!(totals.by_step["review"].tokens_out, 8);
    assert!(!totals.by_step["review"].cost_complete);
    assert_eq!(provider.requests().len(), 3);
    assert_eq!(provider.requests()[0].model, r.model);
}

#[test]
fn failed_call_records_no_spend() {
    let (_dir, path) = support::spend_path();
    let provider = ScriptedProvider::new(vec![Err(ProviderError::NoKey)]);
    assert!(
        call_role(
            &provider,
            &resolve(&support::config(), &Role::Judge),
            "signals",
            "packet",
            json!({}),
            Some(&path)
        )
        .is_err()
    );
    assert!(!path.exists());
    assert_eq!(summary(&path).unwrap().run.calls, 0);
}
