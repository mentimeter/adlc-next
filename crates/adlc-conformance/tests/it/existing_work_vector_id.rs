#[test]
fn planner_existing_work_vector_uses_the_signals_prefix_without_an_exemption() {
    let line = include_str!("../../../../conformance/vectors/signals/rules.jsonl")
        .lines()
        .find(|line| line.contains("planner-cannot-raise-existing-work"))
        .unwrap();
    let mut value: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!(value["id"], "signals.planner-cannot-raise-existing-work");
    value["id"] = serde_json::json!("rules.planner-cannot-raise-existing-work");
    assert!(adlc_conformance::schema::check_vector("signals/rules.jsonl", &value).is_err());
}
