use adlc_signals::{Signal, SignalSet, Source};

const SOURCES: &str = r#"["request","diff","repo-config","ci","chain","branch"]"#;

#[test]
fn every_contract_source_round_trips() {
    let sources: Vec<Source> = serde_json::from_str(SOURCES).unwrap();
    assert_eq!(serde_json::to_string(&sources).unwrap(), SOURCES);
}

#[test]
fn a_ci_signal_loads_from_signals_json() {
    let text = r#"[
        {"id":"sensitive-code","from":"ci","reason":"a CI check flagged it"},
        {"id":"future-signal","from":"ci","reason":"a newer CI rule"}
    ]"#;
    let set: SignalSet = serde_json::from_str(text).unwrap();
    let saved: serde_json::Value = serde_json::to_value(&set).unwrap();
    assert!(saved.as_array().unwrap().iter().all(|s| s["from"] == "ci"));
    let signal: Signal = serde_json::from_value(saved[0].clone()).unwrap();
    assert_eq!(signal.from, Source::Ci);
}
