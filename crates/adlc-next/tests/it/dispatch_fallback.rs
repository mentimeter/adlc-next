use crate::review_support;

use serde_json::{Value, json};

#[test]
fn reviewer_prefers_other_family_and_records_its_model() {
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
}
