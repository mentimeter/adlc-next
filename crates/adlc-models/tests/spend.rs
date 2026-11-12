mod support;
use adlc_models::*;
use serde_json::json;

#[test]
fn spend_is_summed_per_step_and_run() {
    let path = support::spend_path();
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
    let path = support::spend_path();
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
