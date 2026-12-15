//! Specialties: a specialist planner writes its brief before the main planner plans
//! (contract §11.2, "Specialties").
use crate::support;
use serde_json::{Value, json};
use support::git;
use support::model::{Call, Model};

const PACK: &str = r#"{"schema": "adlc.external-pack/1", "id": "ui", "version": "1.0.0",
  "specialty": {"description": "UI work built from a design file or a mock.",
    "hosts": ["figma.example"], "guide": "guide.md"}}"#;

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

const DATA_PACK: &str = r#"{"schema": "adlc.external-pack/1", "id": "data", "version": "1.0.0",
  "specialty": {"description": "Changes to the data platform.", "words": ["warehouse"], "guide": "guide.md"}}"#;

#[test]
fn matched_specialties_brief_in_pack_order_before_the_main_planner() {
    let mut model = Model::signal_driven("specialty-briefs");
    let config = json!({"signing":{"mode":"unsigned"},
        "packs":{"use":["accessibility","design","rust-lint","typescript-lint"],"external":[
            {"id":"ui","path":"tools/ui-pack"},{"id":"data","path":"tools/data-pack"}]}});
    let guide = "# Guide\n\nList the frames, states and tokens that the request needs.\n";
    for (path, text) in [
        (".adlc/config.json", config.to_string()),
        ("tools/ui-pack/pack.json", PACK.to_string()),
        ("tools/ui-pack/guide.md", guide.into()),
        ("tools/data-pack/pack.json", DATA_PACK.to_string()),
        ("tools/data-pack/guide.md", guide.into()),
    ] {
        let file = model.repo.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    git(&model.repo, &["add", "-A"]);
    git(
        &model.repo,
        &["commit", "--no-gpg-sign", "-qm", "Add the packs"],
    );

    let started = model.one(Call::send_with(
        "start",
        json!({"request": "Change the settings page to match https://www.figma.example/design/abc/Settings and the wireframe, and save on change."}),
    ));
    let run = started["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"))
        .to_string();
    assert_eq!(started["step"], "plan", "{started}");
    assert!(
        started["notice"].as_str().is_some_and(|n| n.contains(
            r#"Specialties: design (rule: the request names "wireframe"); ui (rule: the request links figma.example)."#
        )),
        "{started}"
    );
    let saved = record(&model, &run);
    let matched: Vec<(&str, &str)> = saved["matched"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["id"].as_str().unwrap(), d["from"].as_str().unwrap()))
        .collect();
    assert_eq!(matched, [("design", "rule"), ("ui", "rule")], "{saved}");
    assert_eq!(saved["unmatched"][0]["id"], "data", "{saved}");
    assert_eq!(
        saved["unmatched"][0]["reason"], "no judge: only rules match a specialty; left out",
        "{saved}"
    );
    let state = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let header = std::fs::read_to_string(state.join("specialty-design.md")).unwrap();
    assert!(
        header.contains("from the built-in `design` pack"),
        "{header}"
    );
    let header = std::fs::read_to_string(state.join("specialty-ui.md")).unwrap();
    assert!(
        header.contains("from `tools/ui-pack/guide.md` in the run base"),
        "{header}"
    );

    let mut reply = started;
    for id in ["design", "ui"] {
        assert_eq!(
            reply["dispatch"]["role"],
            format!("planner.{id}"),
            "{reply}"
        );
        let brief_file = format!(".adlc/changes/{run}/brief-{id}.md");
        let brief = reply["dispatch"]["brief"].as_str().unwrap();
        assert!(brief.contains(&brief_file), "{brief}");
        assert!(brief.contains(&format!("specialty-{id}.md")), "{brief}");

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
            brief_file,
            "# Brief\n\nThe settings frame has a saved state.\n",
        )]);
        reply = model.one(Call::send("next"));
    }
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    let brief = reply["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains(&format!(
            "Specialist briefs: `.adlc/changes/{run}/brief-design.md`, `.adlc/changes/{run}/brief-ui.md`."
        )),
        "{brief}"
    );
}
