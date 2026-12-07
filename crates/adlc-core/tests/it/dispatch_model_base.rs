use crate::support;

use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use support::model::{Call, Model};

fn run(base: &str) -> (Stub, Model, Value) {
    let stub = Stub::with_catalogue(
        vec![],
        Response::json(200, json!({"data":[{"id":"other/second"}]})),
    );
    let mut model = Model::builtin("dispatch-model-base").with_env(vec![
        ("ADLC_AI_GATEWAY_URL", stub.url()),
        ("AI_GATEWAY_API_KEY", ["fixture", "key"].join("-")),
    ]);
    model.replay(vec![Call::write(".adlc/config.json", json!({
        "signing":{"mode":"unsigned"},"test":{"command":"git status --short"},
        "models":{"strengths":{"mid":["acme/first","other/second"]},"roles":{"planner":{"strength":"mid","effort":"high"}}}
    }).to_string())]);
    let mut harness = json!({"modelNaming":"provider-prefix","modelProvider":"bridge","agents":["general"],"defaultAgent":"general"});
    match base {
        "match" => harness["modelBaseURL"] = json!(stub.url()),
        "wrong-type" => harness["modelBaseURL"] = json!(42),
        _ => {}
    }
    let reply = model.one(Call::send_with("start", json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":harness})));
    (stub, model, reply)
}

#[test]
fn matching_model_base_falls_back_and_logs() {
    let (stub, model, reply) = run("match");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["dispatch"]["model"], "bridge/other/second#high");
    assert_eq!(reply["dispatch"]["gatewayModel"], "other/second");
    assert_eq!(
        reply["dispatch"]["note"],
        "Fallback: other/second (acme/first not listed by the gateway catalogue)."
    );
    let events: Vec<_> = model
        .log(reply["run"].as_str().unwrap())
        .into_iter()
        .filter(|v| v["event"] == "model-fallback")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["from"], "acme/first");
    assert_eq!(events[0]["to"], "other/second");
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn unknown_model_base_keeps_dispatch_without_get() {
    let (stub, mut model, reply) = run("absent");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["dispatch"]["model"], "bridge/acme/first#high");
    assert!(reply["dispatch"]["note"].is_null());
    let original = reply["dispatch"].clone();
    let unchanged = model.one(Call::send("next"));
    assert_eq!(unchanged["dispatch"], original);
    for base in [format!("{}/other", stub.url()), "not a URL".into()] {
        let next = model.one(Call::send_with(
            "next",
            json!({"harness":{
                "modelNaming":"provider-prefix","modelProvider":"bridge","agents":["general"],
                "defaultAgent":"general","modelBaseURL":base
            }}),
        ));
        assert_eq!(next["ok"], true, "{base}: {next}");
        assert_eq!(next["dispatch"], original, "{base}");
    }
    assert_eq!(stub.catalogue_requests().len(), 0);
}

#[test]
fn wrong_model_base_type_is_bad_request() {
    let (stub, _, reply) = run("wrong-type");
    assert_eq!(reply["refusal"]["code"], "bad-request", "{reply}");
    assert_eq!(stub.catalogue_requests().len(), 0);
}

fn privacy_fixture() -> (Stub, Model, String, String) {
    let stub = Stub::with_catalogue(
        vec![],
        Response::json(200, json!({"data":[{"id":"other/second"}]})),
    );
    let segment = ["synthetic", "private", "path"].join("-");
    let base = format!("{}/{segment}", stub.url());
    let mut model = Model::builtin("dispatch-privacy").with_env(vec![
        ("ADLC_AI_GATEWAY_URL", base.clone()),
        ("AI_GATEWAY_API_KEY", ["fixture", "key"].join("-")),
    ]);
    model.replay(vec![Call::write(".adlc/config.json", json!({
        "signing":{"mode":"unsigned"},"test":{"command":"git status --short"},
        "models":{"strengths":{"mid":["acme/first","other/second"]},"roles":{"planner":{"strength":"mid","effort":"high"}}}
    }).to_string())]);
    (stub, model, base, segment)
}

fn privacy_harness(base: Option<&str>) -> Value {
    let mut harness = json!({"modelNaming":"provider-prefix","modelProvider":"bridge","agents":["general"],"defaultAgent":"general"});
    if let Some(base) = base {
        harness["modelBaseURL"] = json!(base);
    }
    harness
}

fn privacy_state_path(model: &Model, run: &str) -> std::path::PathBuf {
    model
        .repo
        .join(".git/adlc-next/runs")
        .join(run)
        .join("state.json")
}

#[test]
fn privacy_matching_base_is_not_stored_and_fallback_survives_done() {
    let (stub, mut model, base, segment) = privacy_fixture();
    let started = model.one(Call::send_with(
        "start",
        json!({
            "request":"Synthetic change","capabilities":{"modelPerDispatch":true},
            "harness":privacy_harness(Some(&base))
        }),
    ));
    assert_eq!(started["ok"], true);
    assert_eq!(started["dispatch"]["model"], "bridge/other/second#high");
    assert_eq!(stub.catalogue_requests().len(), 1);
    let run = started["run"].as_str().unwrap();
    let path = privacy_state_path(&model, run);
    let state = std::fs::read_to_string(&path).unwrap();
    assert!(!state.contains(&base));
    assert!(!state.contains(&segment));
    let parsed: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(parsed["harness_base_gateway"], true);
    let log = std::fs::read_to_string(path.with_file_name("log.jsonl")).unwrap();
    assert!(!log.contains(&base));
    assert!(!log.contains(&segment));
    let next = model.one(Call::send("next"));
    assert_eq!(next["dispatch"]["model"], "bridge/other/second#high");
    let _ = model.one(Call::send("done"));
    let after = model.one(Call::send("next"));
    assert_eq!(after["dispatch"]["model"], "bridge/other/second#high");
    let state = std::fs::read_to_string(&path).unwrap();
    let log = std::fs::read_to_string(path.with_file_name("log.jsonl")).unwrap();
    assert!(!state.contains(&segment));
    assert!(!log.contains(&segment));
}

#[test]
fn privacy_absent_and_nonmatching_base_leave_decision_false() {
    let (stub, mut model, base, _) = privacy_fixture();
    let started = model.one(Call::send_with(
        "start",
        json!({
            "request":"Synthetic change","capabilities":{"modelPerDispatch":true},
            "harness":privacy_harness(None)
        }),
    ));
    assert_eq!(started["dispatch"]["model"], "bridge/acme/first#high");
    let path = privacy_state_path(&model, started["run"].as_str().unwrap());
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["harness_base_gateway"], false);
    let mismatch = format!("{base}/other");
    let next = model.one(Call::send_with(
        "next",
        json!({"harness":privacy_harness(Some(&mismatch))}),
    ));
    assert_eq!(next["dispatch"]["model"], "bridge/acme/first#high");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["harness_base_gateway"], false);
    assert_eq!(stub.catalogue_requests().len(), 0);
}

#[test]
fn privacy_adapter_cannot_set_gateway_decision() {
    let (stub, mut model, _, _) = privacy_fixture();
    let mut harness = privacy_harness(None);
    harness["modelBaseGateway"] = json!(true);
    let reply = model.one(Call::send_with("start", json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":harness})));
    assert_eq!(reply["refusal"]["code"], "bad-request");
    assert_eq!(stub.catalogue_requests().len(), 0);
}

#[test]
fn privacy_old_state_needs_a_new_report() {
    let (stub, mut model, base, _) = privacy_fixture();
    let started = model.one(Call::send_with("start", json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":privacy_harness(None)})));
    let path = privacy_state_path(&model, started["run"].as_str().unwrap());
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state
        .as_object_mut()
        .unwrap()
        .remove("harness_base_gateway");
    state["harness"]["modelBaseURL"] = json!(base);
    std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    let next = model.one(Call::send("next"));
    assert_eq!(next["ok"], true);
    assert_eq!(next["dispatch"]["model"], "bridge/acme/first#high");
    assert_eq!(stub.catalogue_requests().len(), 0);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(!saved.contains(&base));
    let next = model.one(Call::send_with(
        "next",
        json!({"harness":privacy_harness(Some(&base))}),
    ));
    assert_eq!(next["dispatch"]["model"], "bridge/other/second#high");
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn privacy_log_omits_base_on_start_and_next() {
    let (_, mut model, base, segment) = privacy_fixture();
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Synthetic change","harness":privacy_harness(Some(&base))}),
    ));
    let path = privacy_state_path(&model, started["run"].as_str().unwrap());
    let next = model.one(Call::send_with(
        "next",
        json!({"harness":privacy_harness(Some(&base))}),
    ));
    assert_eq!(next["ok"], true);
    let log = std::fs::read_to_string(path.with_file_name("log.jsonl")).unwrap();
    assert!(!log.contains(&base));
    assert!(!log.contains(&segment));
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
fn privacy_new_report_replaces_gateway_decision() {
    let (stub, mut model, base, _) = privacy_fixture();
    let started = model.one(Call::send_with("start", json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":privacy_harness(Some(&base))})));
    assert_eq!(started["dispatch"]["model"], "bridge/other/second#high");
    let path = privacy_state_path(&model, started["run"].as_str().unwrap());
    let mismatch = format!("{base}/other");
    let next = model.one(Call::send_with(
        "next",
        json!({"harness":privacy_harness(Some(&mismatch))}),
    ));
    assert_eq!(next["dispatch"]["model"], "bridge/acme/first#high");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["harness_base_gateway"], false);
    let next = model.one(Call::send("next"));
    assert_eq!(next["dispatch"]["model"], "bridge/acme/first#high");
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn privacy_later_done_reuses_gateway_decision() {
    let (stub, mut model, base, _) = privacy_fixture();
    let started = model.one(Call::send_with("start", json!({"request":"Synthetic change","capabilities":{"modelPerDispatch":true},"harness":privacy_harness(Some(&base))})));
    assert_eq!(started["dispatch"]["model"], "bridge/other/second#high");
    let path = privacy_state_path(&model, started["run"].as_str().unwrap());
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    // Simulate a later step so done for an already-completed plan returns its packet.
    state["open"] = json!(1);
    // An owner answer that waits for a link keeps the planner dispatch in `questions`.
    state["answers"] = json!([{"question":"D1","text":"CSV"}]);
    std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    model.replay(vec![Call::Restart {
        session: "s-1".into(),
    }]);
    let done = model.one(Call::send_with("done", json!({"step":"plan"})));
    assert_eq!(done["ok"], true);
    assert_eq!(done["step"], "questions");
    assert_eq!(done["dispatch"]["model"], "bridge/other/second#high");
    assert_eq!(stub.catalogue_requests().len(), 2);
}

#[test]
fn privacy_direct_state_save_removes_legacy_base() {
    let (_, mut model, base, segment) = privacy_fixture();
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Synthetic change","harness":privacy_harness(None)}),
    ));
    let path = privacy_state_path(&model, started["run"].as_str().unwrap());
    let mut old: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("harness_base_gateway");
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
    assert_eq!(saved["harness_base_gateway"], false);
}
