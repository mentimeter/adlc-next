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
        resolve(&config, &Role::Planner).dispatch("Plan the change.", None),
        json!({"role":"planner", "gatewayModel":"acme/planner", "model":null, "agent":null,
        "effort":"high", "brief":"Act as the planner for this run. Plan the change.",
        "selfDispatch":"No harness agents: act as the planner yourself, or start a subagent with this brief.",
        "unmapped":[
            {"field":"model","reason":"The adapter did not report harness naming.","next":"Update the adapter to report harness naming, then call next."},
            {"field":"agent","reason":"The adapter did not report harness agents.","next":"Update the adapter to report harness agents, then call next."}
        ]})
    );
}
