mod support;
use adlc_models::*;
use serde_json::json;

#[test]
fn resolution_dispatch_has_only_the_contract_fields() {
    let config = ModelsConfig::from_config_json(Some(
        r#"{"models":{"roles":{"planner":{"model":"acme/planner","effort":"high"}}}}"#,
    ))
    .unwrap();
    assert_eq!(
        resolve(&config, &Role::Planner).dispatch("Plan the change."),
        json!({"role":"planner", "model":"acme/planner", "effort":"high", "brief":"Plan the change."})
    );
}
