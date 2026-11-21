mod support;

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
        "mismatch" => harness["modelBaseURL"] = json!(format!("{}/other", stub.url())),
        "malformed" => harness["modelBaseURL"] = json!("not a URL"),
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
