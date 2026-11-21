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
    for url in ["https://example.test/v1", "not a URL"] {
        report["modelBaseURL"] = json!(url);
        assert_eq!(Harness::parse(&report).unwrap().to_value(), report);
    }
    report["modelBaseURL"] = json!(42);
    assert!(
        Harness::parse(&report)
            .unwrap_err()
            .contains("modelBaseURL")
    );
}
