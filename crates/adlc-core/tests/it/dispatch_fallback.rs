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

/// Step dispatch never asks the gateway catalogue: the dispatch keeps the resolved model, also
/// with a gateway key and a catalogue that does not list that model (contract 7.4).
#[test]
fn dispatch_keeps_the_resolved_model_without_a_catalogue_lookup() {
    let unlisted = || catalogue(json!([{"id":"other/second","type":"language"}]));
    for (name, catalogue, naming, per_dispatch, pinned, key) in [
        ("unlisted", unlisted(), "gateway", true, false, true),
        (
            "non-language",
            catalogue(json!([{"id":"acme/first","type":"embedding"},{"id":"other/second"}])),
            "gateway",
            true,
            false,
            true,
        ),
        (
            "listed",
            catalogue(json!([{"id":"acme/first"},{"id":"other/second"}])),
            "gateway",
            true,
            false,
            true,
        ),
        (
            "failed",
            Response::text(503, "unavailable".into()),
            "gateway",
            true,
            false,
            true,
        ),
        (
            "stalled",
            Response::stall(Duration::from_secs(60)),
            "gateway",
            true,
            false,
            true,
        ),
        (
            "provider-prefix",
            unlisted(),
            "provider-prefix",
            true,
            false,
            true,
        ),
        ("pinned", unlisted(), "gateway", true, true, true),
        ("no key", unlisted(), "gateway", true, false, false),
        (
            "no per-dispatch model",
            unlisted(),
            "gateway",
            false,
            false,
            true,
        ),
    ] {
        let start = Instant::now();
        let (stub, mut model, reply) = fixture(catalogue, naming, per_dispatch, pinned, key);
        // A stalled catalogue would hold the reply for a minute if the core asked it.
        assert!(start.elapsed() < Duration::from_secs(30), "{name}");
        assert!(
            reply["dispatch"]["model"] == "acme/first"
                || reply["dispatch"]["model"] == "bridge/acme/first#high"
                || reply["dispatch"]["model"].is_null(),
            "{name}: {reply}"
        );
        assert!(
            !reply["dispatch"]["note"]
                .as_str()
                .unwrap_or_default()
                .contains("catalogue"),
            "{name}: {reply}"
        );
        let again = model.one(Call::send("next"));
        assert_eq!(
            again["dispatch"]["model"], reply["dispatch"]["model"],
            "{name}"
        );
        let events = model
            .log(reply["run"].as_str().unwrap())
            .into_iter()
            .filter(|v| v["event"] == "model-fallback")
            .count();
        assert_eq!(events, 0, "{name}");
        assert_eq!(stub.catalogue_requests().len(), 0, "{name}");
    }
}

#[test]
fn reviewer_prefers_other_family_and_records_its_model() {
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
        assert_eq!(reply["dispatch"]["model"], "other/first", "{reply}");
        assert_eq!(reply["dispatch"]["effort"], "high");
        let note = reply["dispatch"]["note"].as_str().unwrap();
        assert!(
            note.contains("Replaced acme/builder with other/first"),
            "{note}"
        );
        assert!(!note.contains("catalogue"), "{note}");
        let recorded: Value = serde_json::from_slice(
            &std::fs::read(dir.join("review-model-r1-correctness.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(recorded, "other/first");
        return;
    }
    let stub = Stub::with_catalogue(
        vec![],
        catalogue(json!([{"id":"acme/second"},{"id":"third/third"}])),
    );
    let output = adlc_conformance::core::isolated_command(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "dispatch_fallback::reviewer_prefers_other_family_and_records_its_model",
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
    assert_eq!(stub.catalogue_requests().len(), 0);
}
