use crate::support;
use serde_json::{Value, json};
use support::model::{Call, Model};

#[test]
fn dispatch_packets_require_the_exact_model_without_search_or_substitution() {
    let mut no_dispatch = Model::new("no-dispatch-model-rule");
    let reply = no_dispatch.one(Call::send_with("start", json!({"request":"Export rows"})));
    assert!(reply["dispatch"].is_null(), "{reply}");
    assert!(
        !reply["instruction"]
            .as_str()
            .unwrap()
            .contains("dispatch.model"),
        "{reply}"
    );
    for model_per_dispatch in [false, true] {
        let mut model = Model::builtin("exact-dispatch-model");
        let reply = model.one(Call::send_with(
            "start",
            json!({"request":"Export rows","capabilities":{"modelPerDispatch":model_per_dispatch},
                "harness":{"modelProvider":"bridge","modelNaming":"provider-prefix","agents":["general"],"defaultAgent":"general"}}),
        ));
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(!reply["dispatch"].is_null(), "{reply}");
        let instruction = reply["instruction"].as_str().unwrap();
        if !model_per_dispatch {
            assert!(reply["dispatch"]["model"].is_null(), "{reply}");
            assert!(!instruction.contains("dispatch.model"), "{reply}");
            assert!(!reply["dispatch"]["unmapped"].is_null(), "{reply}");
            continue;
        }
        assert!(reply["dispatch"]["model"].is_string(), "{reply}");
        for fragment in [
            "Pass dispatch.model",
            "exactly as given",
            "explicit model request",
            "do not ask the owner to confirm it",
            "Never search the model list",
            "substitute another model or variant",
            "if the harness refuses",
            "call next",
            "relay the refusal",
        ] {
            assert!(instruction.contains(fragment), "{reply}");
        }
    }
}

#[test]
fn dispatch_vectors_pass_over_serve() {
    let vectors = include_str!("../../../../conformance/vectors/adapter/dispatch.jsonl");
    for line in vectors.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let mut model = Model::builtin(v["id"].as_str().unwrap());
        model.replay(vec![Call::write(
            ".adlc/config.json",
            json!({"models":v["models"]}).to_string(),
        )]);
        let mut request = json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":v["modelPerDispatch"]}});
        if let Some(harness) = v.get("harness") {
            request["harness"] = harness.clone();
        }
        let reply = model.one(Call::send_with("start", request));
        assert_eq!(reply["ok"], true, "{v}: {reply}");
        let dispatch = &reply["dispatch"];
        let expected = &v["expect"];
        for field in ["gatewayModel", "role", "model", "agent", "effort", "title"] {
            assert!(
                dispatch.get(field).is_some(),
                "{v}: missing {field}: {reply}"
            );
            assert_eq!(dispatch[field], expected[field], "{v}: {field}: {reply}");
        }
        assert!(
            reply["instruction"]
                .as_str()
                .unwrap()
                .contains("Pass dispatch.title as the subagent tool's description."),
            "{v}: {reply}"
        );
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
        if let Some(text) = expected["modelReasonContains"].as_str() {
            let entry = unmapped
                .into_iter()
                .flatten()
                .find(|entry| entry["field"] == "model")
                .unwrap_or_else(|| panic!("{v}: no model entry: {reply}"));
            assert!(
                entry["reason"].as_str().unwrap().contains(text),
                "{v}: {reply}"
            );
        }
        if fields.is_empty() {
            assert!(dispatch["unmapped"].is_null(), "{v}: {reply}");
        }
    }
}
