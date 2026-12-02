//! The capture ladder of the `visual-check` pack, checked against the conformance vectors
//! (contract §11.2, "Visual-check pack").
use adlc_packs::rule_packs;
use adlc_packs::visual_check::{self, Rung};
use serde_json::{Value, json};

fn git(top: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Synthetic",
            "-c",
            "user.email=synthetic@example.test",
        ])
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// The config with `vector[key]` as packs.visual-check.
fn config(vector: &Value, key: &str) -> String {
    let mut packs = rule_packs::recommended().unwrap();
    packs.push("visual-check".into());
    let mut config = json!({"packs": {"use": packs, "visual-check": vector[key]}});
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
        let scratch = adlc_conformance::fixture::Scratch::temp("visual-ladder");
        let top: &std::path::Path = &scratch;
        git(top, &["init", "--quiet"]);
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(top.join(".adlc/config.json"), config(&vector, "settings")).unwrap();
        for file in vector["files"].as_array().unwrap() {
            let path = top.join(file.as_str().unwrap());
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "export {};\n").unwrap();
        }
        git(top, &["add", "-A"]);
        git(top, &["commit", "--quiet", "-m", "Synthetic base"]);
        let base = git(top, &["rev-parse", "HEAD"]);
        // Settings that only the branch holds never apply.
        if vector.get("working").is_some() {
            std::fs::write(top.join(".adlc/config.json"), config(&vector, "working")).unwrap();
            git(
                top,
                &["commit", "--quiet", "-am", "Synthetic branch config"],
            );
        }
        let (settings, storybook) = visual_check::at_base(top, &base).unwrap().unwrap();
        let changed: Vec<String> = serde_json::from_value(vector["changed"].clone()).unwrap();
        let rung = visual_check::rung(top, &settings, storybook.as_ref(), &changed);
        let expect = &vector["expect"];
        let ok = match &rung {
            Rung::Stories { targets, command } => {
                expect["rung"] == "stories"
                    && expect["targets"] == json!(targets)
                    && expect.get("command").is_none_or(|c| c == command)
            }
            Rung::Preview { preview } => {
                expect["rung"] == "preview"
                    && expect["targets"] == json!(preview.pages)
                    && expect.get("command").is_none_or(|c| *c == preview.command)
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
