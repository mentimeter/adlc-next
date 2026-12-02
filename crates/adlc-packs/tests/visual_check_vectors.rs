//! The capture ladder of the `visual-check` pack, checked against the conformance vectors
//! (contract §11.2, "Visual-check pack").
use adlc_packs::rule_packs;
use adlc_packs::visual_check::{self, Rung};
use serde_json::{Value, json};

fn config(vector: &Value) -> String {
    let mut packs = rule_packs::recommended().unwrap();
    packs.push("visual-check".into());
    let mut config = json!({"packs": {"use": packs, "visual-check": vector["settings"]}});
    if vector["storybook"] == true {
        config["packs"]["use"]
            .as_array_mut()
            .unwrap()
            .push("storybook".into());
        config["packs"]["storybook"] = json!({"build": "npm run build-storybook"});
    }
    config.to_string()
}

#[test]
fn ladder_vectors_pass() {
    let mut failures = vec![];
    let mut count = 0;
    let text = include_str!("../../../conformance/vectors/packs/visual-check.jsonl");
    for line in text.lines() {
        let vector: Value = serde_json::from_str(line).unwrap();
        if vector["kind"] != "ladder" {
            continue;
        }
        count += 1;
        let top = std::env::temp_dir().join(format!(
            "adlc-visual-ladder-{}-{}",
            std::process::id(),
            vector["id"].as_str().unwrap()
        ));
        let _ = std::fs::remove_dir_all(&top);
        for file in vector["files"].as_array().unwrap() {
            let path = top.join(file.as_str().unwrap());
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "export {};\n").unwrap();
        }
        let choice = rule_packs::choice(Some(&config(&vector))).unwrap();
        let changed: Vec<String> = serde_json::from_value(vector["changed"].clone()).unwrap();
        let rung = visual_check::rung(
            &top,
            choice.visual_check.as_ref().unwrap(),
            choice.storybook.as_ref(),
            &changed,
        );
        let _ = std::fs::remove_dir_all(&top);
        let expect = &vector["expect"];
        let ok = match &rung {
            Rung::Stories { targets, .. } => {
                expect["rung"] == "stories" && expect["targets"] == json!(targets)
            }
            Rung::Preview { preview } => {
                expect["rung"] == "preview" && expect["targets"] == json!(preview.pages)
            }
            Rung::None { reason } => {
                expect["rung"] == "none"
                    && reason.contains(expect["reason"].as_str().unwrap())
                    && visual_check::not_run_reason(&rung) == *reason
            }
        };
        if !ok {
            failures.push(format!("{}: got {rung:?}", vector["id"]));
        }
    }
    assert!(count >= 5, "add ladder vectors");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn capture_rungs_record_not_run_until_capture_is_built() {
    let preview = visual_check::Preview {
        command: "npm run capture-pages".into(),
        url: None,
        pages: vec!["/".into(), "/settings".into()],
    };
    let reason = visual_check::not_run_reason(&Rung::Preview { preview });
    assert!(
        reason.contains("not built yet") && reason.contains("2 page(s)"),
        "{reason}"
    );
    let reason = visual_check::not_run_reason(&Rung::Stories {
        command: "npm run capture-stories".into(),
        targets: vec!["src/components/Button.stories.tsx".into()],
    });
    assert!(
        reason.contains("not built yet") && reason.contains("1 story file(s)"),
        "{reason}"
    );
}

#[test]
fn the_visual_check_digest_covers_the_repository_settings() {
    let digest = |settings: Value| {
        let mut packs = rule_packs::recommended().unwrap();
        packs.push("visual-check".into());
        let config = json!({"packs": {"use": packs, "visual-check": settings}}).to_string();
        let choice = rule_packs::choice(Some(&config)).unwrap();
        let pack = choice.packs.iter().find(|pack| pack.id == "visual-check");
        pack.unwrap().digest.clone()
    };
    let shipped = rule_packs::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "visual-check")
        .unwrap()
        .digest
        .clone();
    let empty = digest(json!({}));
    assert_ne!(empty, shipped);
    // Defaults filled in: an explicit default gives the same digest.
    assert_eq!(
        empty,
        digest(json!({"retakes": 3, "tolerance": {"pixels": 0}}))
    );
    assert_ne!(empty, digest(json!({"tolerance": {"channel": 1}})));
    assert_ne!(
        empty,
        digest(json!({"masks": [{"shot": "*", "x": 0, "y": 0, "width": 1, "height": 1}]}))
    );
}
