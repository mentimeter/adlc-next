//! Specialties: a specialist planner writes its brief before the main planner plans
//! (contract §11.2, "Specialties").
use crate::support;
use serde_json::{Value, json};
use support::git;
use support::model::{Call, Model};

const PACK: &str = r#"{"schema": "adlc.external-pack/1", "id": "ui", "version": "1.0.0",
  "specialty": {"description": "UI work built from a design file or a mock.",
    "hosts": ["figma.example"], "brief": "guide.md"}}"#;

fn record(model: &Model, run: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(format!(".git/adlc-next/runs/{run}/specialties.json")),
        )
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn a_matched_specialty_briefs_before_the_main_planner() {
    let mut model = Model::signal_driven("specialty-briefs");
    let config = json!({"signing":{"mode":"unsigned"},
        "packs":{"use":["accessibility","rust-lint","typescript-lint"],"external":[{"id":"ui","path":"tools/ui-pack"}]}});
    for (path, text) in [
        (".adlc/config.json", config.to_string()),
        ("tools/ui-pack/pack.json", PACK.to_string()),
        (
            "tools/ui-pack/guide.md",
            "# Design\n\nList the frames, states and tokens that the request needs.\n".into(),
        ),
    ] {
        let file = model.repo.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    git(&model.repo, &["add", "-A"]);
    git(
        &model.repo,
        &["commit", "--no-gpg-sign", "-qm", "Add the ui pack"],
    );

    let started = model.one(Call::send_with(
        "start",
        json!({"request": "Change the settings page to match https://www.figma.example/design/abc/Settings and save on change."}),
    ));
    let run = started["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"))
        .to_string();
    assert_eq!(started["step"], "plan", "{started}");
    assert_eq!(started["dispatch"]["role"], "planner.ui", "{started}");
    let brief_file = format!(".adlc/changes/{run}/brief-ui.md");
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(brief.contains(&brief_file), "{brief}");
    assert!(brief.contains("specialty-ui.md"), "{brief}");
    let saved = record(&model, &run);
    assert_eq!(saved["matched"][0]["id"], "ui", "{saved}");
    assert_eq!(saved["matched"][0]["from"], "rule", "{saved}");

    // `done` before the brief refuses and names the missing brief.
    let early = model.one(Call::send("done"));
    assert_eq!(early["refusal"]["code"], "not-ready", "{early}");
    assert!(
        early["refusal"]["message"]
            .as_str()
            .is_some_and(|m| m.contains(&brief_file)),
        "{early}"
    );

    model.replay(vec![Call::write(
        brief_file.clone(),
        "# Design brief\n\nThe settings frame has a saved state.\n",
    )]);
    let next = model.one(Call::send("next"));
    assert_eq!(next["dispatch"]["role"], "planner", "{next}");
    let brief = next["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains(&format!("Specialist briefs: `{brief_file}`")),
        "{brief}"
    );
}
