use crate::review_support;
use crate::support;

use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use support::model::{Call, Model};

fn fixture(
    catalogue: Response,
    naming: &str,
    per_dispatch: bool,
    pinned: bool,
    key: bool,
) -> (Stub, Model, Value) {
    let stub = Stub::with_catalogue(vec![], catalogue);
    let mut model = Model::builtin("dispatch-fallback").with_env(vec![
        ("ADLC_AI_GATEWAY_URL", stub.url()),
        (
            "AI_GATEWAY_API_KEY",
            if key {
                ["fixture", "key"].join("-")
            } else {
                String::new()
            },
        ),
    ]);
    let role = if pinned {
        json!({"model":"acme/first"})
    } else {
        json!({"strength":"mid","effort":"high"})
    };
    model.replay(vec![Call::write(
        ".adlc/config.json",
        json!({
            "signing":{"mode":"unsigned"},"test":{"command":"git status --short"},
            "models":{"strengths":{"mid":["acme/first","other/second"]},"roles":{"planner":role}}
        })
        .to_string(),
    )]);
    let reply = model.one(Call::send_with("start", json!({
        "request":"Synthetic change", "capabilities":{"modelPerDispatch":per_dispatch},
        "harness":{"modelNaming":naming,"modelProvider":"bridge","agents":["general"],"defaultAgent":"general"}
    })));
    assert_eq!(reply["ok"], true, "{reply}");
    (stub, model, reply)
}

fn catalogue(data: Value) -> Response {
    Response::json(200, json!({"data":data}))
}

#[test]
fn unlisted_model_switches_and_repeated_next_logs_once() {
    let (stub, mut model, reply) = fixture(
        catalogue(json!([{"id":"other/second","type":"language"}])),
        "gateway",
        true,
        false,
        true,
    );
    assert_eq!(reply["dispatch"]["model"], "other/second");
    assert_eq!(reply["dispatch"]["gatewayModel"], "other/second");
    assert_eq!(reply["dispatch"]["effort"], "high");
    assert_eq!(
        reply["dispatch"]["note"],
        "Fallback: other/second (acme/first not listed by the gateway catalogue)."
    );
    let again = model.one(Call::send("next"));
    assert_eq!(again["dispatch"]["model"], "other/second");
    let events: Vec<_> = model
        .log(reply["run"].as_str().unwrap())
        .into_iter()
        .filter(|v| v["event"] == "model-fallback")
        .collect();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["role"], "planner");
    assert_eq!(events[0]["from"], "acme/first");
    assert_eq!(events[0]["to"], "other/second");
    assert_eq!(events[0]["reason"], "not listed");
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn non_language_model_switches() {
    let (stub, _, reply) = fixture(
        catalogue(json!([{"id":"acme/first","type":"embedding"},{"id":"other/second"}])),
        "gateway",
        true,
        false,
        true,
    );
    assert_eq!(reply["dispatch"]["model"], "other/second");
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn listed_model_stays() {
    let (stub, _, reply) = fixture(
        catalogue(json!([{"id":"acme/first"},{"id":"other/second"}])),
        "gateway",
        true,
        false,
        true,
    );
    assert_eq!(reply["dispatch"]["model"], "acme/first");
    assert!(reply["dispatch"]["note"].is_null());
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn no_listed_candidate_stays() {
    let (stub, _, reply) = fixture(catalogue(json!([])), "gateway", true, false, true);
    assert_eq!(reply["dispatch"]["model"], "acme/first");
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn failed_catalogue_stays_and_is_cached() {
    let (stub, mut model, reply) = fixture(
        Response::text(503, "unavailable".into()),
        "gateway",
        true,
        false,
        true,
    );
    assert_eq!(reply["dispatch"]["model"], "acme/first");
    assert_eq!(
        model.one(Call::send("next"))["dispatch"]["model"],
        "acme/first"
    );
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn stalled_catalogue_fails_open_before_the_stall_ends() {
    let start = Instant::now();
    // The catalogue stalls past the 2 s discovery budget and the 10 s catalogue limit. The event
    // is that dispatch goes on within the budget; the bound leaves room for a loaded host.
    let (stub, mut model, reply) = fixture(
        Response::stall(Duration::from_secs(60)),
        "gateway",
        true,
        false,
        true,
    );
    assert!(
        start.elapsed() < Duration::from_secs(8),
        "elapsed: {:?}",
        start.elapsed()
    );
    assert_eq!(reply["dispatch"]["model"], "acme/first");
    assert_eq!(stub.catalogue_requests().len(), 1);
    let repeat = Instant::now();
    assert_eq!(
        model.one(Call::send("next"))["dispatch"]["model"],
        "acme/first"
    );
    assert!(
        repeat.elapsed() < Duration::from_secs(1),
        "elapsed: {:?}",
        repeat.elapsed()
    );
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn ineligible_dispatches_do_not_fetch_catalogue() {
    for (naming, per_dispatch, pinned, key) in [
        ("provider-prefix", true, false, true),
        ("gateway", true, true, true),
        ("gateway", true, false, false),
        ("gateway", false, false, true),
    ] {
        let (stub, _, reply) = fixture(
            catalogue(json!([{"id":"other/second"}])),
            naming,
            per_dispatch,
            pinned,
            key,
        );
        assert!(
            reply["dispatch"]["model"] == "acme/first"
                || reply["dispatch"]["model"] == "bridge/acme/first#high"
                || reply["dispatch"]["model"].is_null(),
            "{reply}"
        );
        assert_eq!(
            stub.catalogue_requests().len(),
            0,
            "{naming} {per_dispatch} {pinned} {key}"
        );
    }
}

#[test]
fn reviewer_prefers_other_family_and_records_fallback_model() {
    if std::env::var_os("ADLC_FALLBACK_REVIEW_CHILD").is_some() {
        let repo = review_support::Repo::default();
        repo.write(
            ".adlc/config.json",
            &json!({"signing":{"mode":"unsigned"},"models":{
                "strengths":{"mid":["acme/builder","other/first","acme/second","third/third"]},
                "roles":{"reviewer":{"strength":"mid","effort":"high"}}
            }})
            .to_string(),
        );
        let engine = adlc_core::engine::Engine::new(
            repo.top.clone(),
            adlc_core::steps::StepTable::new(vec![adlc_core::steps::Step {
                check: |ctx| adlc_core::review_step::check_with_provider(ctx, None),
                ..adlc_core::review_step::step()
            }])
            .unwrap(),
        );
        let started = engine.handle(&json!({"session":"fixture","op":"start","request":"Synthetic change", "capabilities":{"modelPerDispatch":true}, "harness":{"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"}}));
        assert_eq!(started["ok"], true, "{started}");
        let run = started["run"].as_str().unwrap();
        let run_folder = adlc_evidence::run_folder::name(run, None);
        repo.write(
            &format!(".adlc/changes/{run_folder}/spec.md"),
            "Synthetic spec\n",
        );
        repo.write(&format!(".adlc/changes/{run_folder}/ticket.json"), "{}\n");
        let dir = repo.top.join(format!(".git/adlc-next/runs/{run}"));
        adlc_packs::test_record::accept_planner_ticket(
            &repo.top,
            &adlc_evidence::run_folder::name(run, None),
            &dir,
        )
        .unwrap();
        repo.write("src/a.rs", "changed\n");
        review_support::git(&repo.top, &["add", "."]);
        review_support::git(
            &repo.top,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Synthetic work",
            ],
        );
        let reply = engine.handle(&json!({"session":"fixture","op":"done"}));
        assert_eq!(reply["dispatch"]["role"], "reviewer.correctness", "{reply}");
        assert_eq!(reply["dispatch"]["model"], "third/third", "{reply}");
        assert_eq!(reply["dispatch"]["effort"], "high");
        let note = reply["dispatch"]["note"].as_str().unwrap();
        assert!(
            note.contains("Replaced acme/builder with other/first"),
            "{note}"
        );
        assert!(
            note.contains(
                "Fallback: third/third (other/first not listed by the gateway catalogue)."
            ),
            "{note}"
        );
        let recorded: Value = serde_json::from_slice(
            &std::fs::read(dir.join("review-model-r1-correctness.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(recorded, "third/third");
        return;
    }
    let stub = Stub::with_catalogue(
        vec![],
        catalogue(json!([{"id":"acme/second"},{"id":"third/third"}])),
    );
    let output = adlc_conformance::core::isolated_command(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "dispatch_fallback::reviewer_prefers_other_family_and_records_fallback_model",
            "--nocapture",
        ])
        .env("ADLC_FALLBACK_REVIEW_CHILD", "1")
        .env("ADLC_AI_GATEWAY_URL", stub.url())
        .env("AI_GATEWAY_API_KEY", ["fixture", "key"].join("-"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
    assert_eq!(stub.catalogue_requests().len(), 1);
}

#[test]
fn fallback_log_scrubs_secrets_and_names_the_step() {
    let key = ["fixture", "key"].join("-");
    let first = format!("acme/{key}");
    let stub = Stub::with_catalogue(vec![], catalogue(json!([{"id":"other/second"}])));
    let mut model = Model::builtin("scrub-fallback").with_env(vec![
        ("ADLC_AI_GATEWAY_URL", stub.url()),
        ("AI_GATEWAY_API_KEY", key.clone()),
    ]);
    model.replay(vec![Call::write(
        ".adlc/config.json",
        json!({
            "signing":{"mode":"unsigned"},"test":{"command":"git status --short"},
            "models":{"strengths":{"mid":[first,"other/second"]},"roles":{"planner":"mid"}}
        })
        .to_string(),
    )]);
    let reply = model.one(Call::send_with(
        "start",
        json!({
            "request":"Synthetic change", "capabilities":{"modelPerDispatch":true},
            "harness":{"modelNaming":"gateway","agents":["general"],"defaultAgent":"general"}
        }),
    ));
    assert_eq!(reply["dispatch"]["model"], "other/second");
    let events: Vec<_> = model
        .log(reply["run"].as_str().unwrap())
        .into_iter()
        .filter(|v| v["event"] == "model-fallback")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["step"], "plan");
    assert!(!events[0].to_string().contains(&key), "{:?}", events[0]);
}
