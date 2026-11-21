use adlc_models::Harness;
use serde_json::json;

#[test]
fn model_base_parse_and_round_trip() {
    let base = json!({"modelNaming":"provider-prefix","agents":[]});
    let absent = Harness::parse(&base).unwrap();
    assert_eq!(absent.to_value(), base);
    let mut report = base.clone();
    report["modelBaseURL"] = json!(null);
    assert_eq!(Harness::parse(&report).unwrap().to_value(), base);
    report["modelBaseURL"] = json!("https://example.test/v1");
    let parsed = Harness::parse(&report).unwrap();
    assert_eq!(
        parsed.model_base_url.as_deref(),
        report["modelBaseURL"].as_str()
    );
    assert_eq!(parsed.to_value(), base);
    assert_eq!(
        Harness::parse(&parsed.to_value()).unwrap().model_base_url,
        None
    );
    report["modelBaseURL"] = json!("not a URL");
    let parsed = Harness::parse(&report).unwrap();
    assert_eq!(parsed.model_base_url, None);
    assert_eq!(parsed.to_value(), base);
    report["modelBaseURL"] = json!(42);
    assert!(
        Harness::parse(&report)
            .unwrap_err()
            .contains("modelBaseURL")
    );
}

#[test]
fn model_base_rejects_unsafe_urls_without_refusal() {
    let userinfo = ["u", "p"].join(":");
    let urls = [
        format!("https://{userinfo}@h.example.test/v1?k=1"),
        "https://example.test/v1?k=1".into(),
        "https://example.test/v1#fragment".into(),
        "http://example.test/v1".into(),
    ];
    for url in urls {
        let report = json!({"modelNaming":"gateway","agents":[],"modelBaseURL":url});
        assert_eq!(Harness::parse(&report).unwrap().model_base_url, None);
        assert_eq!(
            Harness::parse(&report).unwrap().to_value(),
            json!({"modelNaming":"gateway","agents":[]})
        );
    }
}

#[test]
fn model_base_rejects_overlong_urls_without_refusal() {
    let url = format!("https://example.test/{}", "x".repeat(3000));
    let report = json!({"modelNaming":"gateway","agents":[],"modelBaseURL":url});
    assert_eq!(Harness::parse(&report).unwrap().model_base_url, None);
    assert_eq!(
        Harness::parse(&report).unwrap().to_value(),
        json!({"modelNaming":"gateway","agents":[]})
    );
}

#[test]
fn model_base_normalizes_origin_and_keeps_reported_path() {
    let report = json!({"modelNaming":"gateway","agents":[],"modelBaseURL":"https://EXAMPLE.test:443/a/../v1/"});
    assert_eq!(
        Harness::parse(&report).unwrap().model_base_url.as_deref(),
        Some("https://example.test/a/../v1/")
    );
    assert!(
        Harness::parse(&report)
            .unwrap()
            .to_value()
            .get("modelBaseURL")
            .is_none()
    );
}
