mod support;
use serde_json::{Value, json};
use support::model::{Call, Model};

#[test]
fn dispatch_vectors_include_explicit_model_settings() {
    for line in include_str!("../../../conformance/vectors/adapter/dispatch.jsonl").lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        assert!(v["models"].is_object(), "{} needs models inputs", v["id"]);
        let config = json!({"models":v["models"]});
        adlc_models::ModelsConfig::from_config_json(Some(&config.to_string())).unwrap();
    }
}

#[test]
fn dispatch_vectors_pass() {
    let vectors = include_str!("../../../conformance/vectors/adapter/dispatch.jsonl");
    for line in vectors.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let mut model = Model::builtin(v["id"].as_str().unwrap());
        model.replay(vec![Call::write(
            ".adlc/config.json",
            r#"{"models":{"roles":{"planner":{"model":"acme/planner","effort":"high"}}}}"#,
        )]);
        let mut request = json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":v["modelPerDispatch"]}});
        if let Some(harness) = v.get("harness") {
            request["harness"] = harness.clone();
        }
        let reply = model.one(Call::send_with("start", request));
        assert_eq!(reply["ok"], true, "{v}: {reply}");
        let dispatch = &reply["dispatch"];
        let expected = &v["expect"];
        for field in ["gatewayModel", "role", "model", "agent", "effort"] {
            assert!(
                dispatch.get(field).is_some(),
                "{v}: missing {field}: {reply}"
            );
            assert_eq!(dispatch[field], expected[field], "{v}: {field}: {reply}");
        }
        assert_eq!(
            dispatch["brief"]
                .as_str()
                .unwrap()
                .starts_with("Act as the planner for this run. "),
            expected["rolePrompt"].as_bool().unwrap(),
            "{v}: {reply}"
        );
        let unmapped = dispatch["unmapped"].as_array();
        let fields: Vec<_> = unmapped
            .into_iter()
            .flatten()
            .map(|entry| {
                for field in ["reason", "next"] {
                    assert!(
                        !entry[field].as_str().unwrap().trim().is_empty(),
                        "{v}: {reply}"
                    );
                }
                entry["field"].clone()
            })
            .collect();
        assert_eq!(json!(fields), expected["unmappedFields"], "{v}: {reply}");
        if fields.is_empty() {
            assert!(dispatch["unmapped"].is_null(), "{v}: {reply}");
        }
    }
}
