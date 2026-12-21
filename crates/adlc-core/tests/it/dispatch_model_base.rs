use crate::support;

use serde_json::{Value, json};
use support::model::{Call, Model};

/// A synthetic model base with a private path segment, which the core must never store.
fn base() -> (String, String) {
    let segment = ["synthetic", "private", "path"].join("-");
    (format!("https://models.example.test/{segment}"), segment)
}

fn model(name: &str) -> Model {
    let mut model = Model::builtin(name);
    model.replay(vec![Call::write(".adlc/config.json", json!({
        "signing":{"mode":"unsigned"},"test":{"command":"git status --short"},
        "models":{"strengths":{"mid":["acme/first","other/second"]},"roles":{"planner":{"strength":"mid","effort":"high"}}}
    }).to_string())]);
    model
}

fn harness(base: Option<Value>) -> Value {
    let mut harness = json!({"modelNaming":"provider-prefix","modelProvider":"bridge","agents":["general"],"defaultAgent":"general"});
    if let Some(base) = base {
        harness["modelBaseURL"] = base;
    }
    harness
}

fn state_path(model: &Model, run: &str) -> std::path::PathBuf {
    model
        .repo
        .join(".git/adlc-next/runs")
        .join(run)
        .join("state.json")
}

#[test]
fn a_reported_model_base_keeps_the_resolved_model_and_is_never_stored() {
    let (base, segment) = base();
    let mut model = model("dispatch-model-base");
    let started = model.one(Call::send_with(
        "start",
        json!({
            "request":"Synthetic change","capabilities":{"modelPerDispatch":true},
            "harness":harness(Some(json!(base)))
        }),
    ));
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["dispatch"]["model"], "bridge/acme/first#high");
    assert_eq!(started["dispatch"]["gatewayModel"], "acme/first");
    assert!(started["dispatch"]["note"].is_null());
    let path = state_path(&model, started["run"].as_str().unwrap());
    for other in [format!("{base}/other"), "not a URL".into()] {
        let next = model.one(Call::send_with(
            "next",
            json!({"harness":harness(Some(json!(other)))}),
        ));
        assert_eq!(
            next["dispatch"]["model"], "bridge/acme/first#high",
            "{next}"
        );
    }
    let state = std::fs::read_to_string(&path).unwrap();
    let log = std::fs::read_to_string(path.with_file_name("log.jsonl")).unwrap();
    for text in [&state, &log] {
        assert!(!text.contains(&base));
        assert!(!text.contains(&segment));
    }
    let entries: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for op in ["start", "next"] {
        let entry = entries
            .iter()
            .find(|entry| entry["request"]["op"] == op)
            .unwrap();
        assert!(entry["request"]["harness"].get("modelBaseURL").is_none());
        assert_eq!(entry["request"]["harness"]["modelProvider"], "bridge");
    }
}

#[test]
fn wrong_model_base_type_is_bad_request() {
    let mut model = model("dispatch-model-base-type");
    let reply = model.one(Call::send_with(
        "start",
        json!({
            "request":"Synthetic change","capabilities":{"modelPerDispatch":true},
            "harness":harness(Some(json!(42)))
        }),
    ));
    assert_eq!(reply["refusal"]["code"], "bad-request", "{reply}");
}

#[test]
fn a_direct_state_save_removes_a_stored_model_base() {
    let (base, segment) = base();
    let mut model = model("dispatch-model-base-save");
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Synthetic change","harness":harness(None)}),
    ));
    let path = state_path(&model, started["run"].as_str().unwrap());
    let mut old: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    old["harness"]["modelBaseURL"] = json!(base);
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();

    // Signals reads the file directly, bypassing state::load.
    let state: adlc_core::state::RunState =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(
        state
            .harness
            .as_ref()
            .unwrap()
            .get("modelBaseURL")
            .is_some()
    );
    adlc_core::state::save_atomic(path.parent().unwrap(), &state).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(!saved.contains(&base));
    assert!(!saved.contains(&segment));
    let saved: Value = serde_json::from_str(&saved).unwrap();
    assert!(saved["harness"].get("modelBaseURL").is_none());
    assert_eq!(saved["harness"]["modelProvider"], "bridge");
}
