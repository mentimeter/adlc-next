//! Specialties: a specialist planner writes its brief before the main planner plans
//! (contract §11.2, "Specialties").
use crate::support;
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use support::git;
use support::model::{Call, Model};

const PACK: &str = r#"{"schema": "adlc.external-pack/1", "id": "ui", "version": "1.0.0",
  "specialty": {"description": "UI work built from a design file or a mock.",
    "hosts": ["figma.example"], "guide": "guide.md"}}"#;

fn record(model: &Model, run: &str) -> Value {
    record_in(&model.repo, run)
}

fn record_in(repo: &std::path::Path, run: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(repo.join(format!(".git/adlc-next/runs/{run}/specialties.json"))).unwrap(),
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
    // The team rules file names the briefs, so the brief keeps its word limit.
    assert!(brief.contains("team-rules.md"), "{brief}");
    assert!(!brief.contains("brief-design.md"), "{brief}");
    let list = std::fs::read_to_string(state.join("team-rules.md")).unwrap();
    for id in ["design", "ui"] {
        assert!(
            list.contains(&format!("- `.adlc/changes/{run}/brief-{id}.md`")),
            "{list}"
        );
    }
    assert!(list.contains("`Input missing:`"), "{list}");
}

/// With `origin` and a judge, the specialty judge frame comes before the publication frame.
/// A legacy adapter has used its one work frame on the signal judge, so the specialty judge
/// does not run.
fn judged_start_frames(name: &str, phased: bool) {
    if std::env::var_os("ADLC_SPECIALTY_SERVE_CHILD").is_none() {
        let reply = |answer: Value| {
            Response::json(
                200,
                json!({"model":"synthetic/judge","choices":[{"message":{"content":answer.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
            )
        };
        let signals = json!({"verdicts":[{"signal":"behavior-change","verdict":"add","reason":"behavior"},{"signal":"unclear-request","verdict":"none","reason":"clear"}]});
        let design =
            json!({"verdicts":[{"specialty":"design","verdict":"add","reason":"a new screen"}]});
        let stub = Stub::start(vec![reply(signals), reply(design)]);
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                format!("specialty::{name}").as_str(),
                "--nocapture",
            ])
            .env("ADLC_SPECIALTY_SERVE_CHILD", "1")
            .env(adlc_models::ApiKey::ENV, ["synthetic", "key"].join("-"))
            .env(adlc_models::GatewayProvider::BASE_ENV, stub.url())
            .env(adlc_models::GatewayProvider::CURL_ENV, "curl")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        assert_eq!(stub.requests().len(), if phased { 2 } else { 1 });
        return;
    }
    let repo = support::scratch_repo("specialty-frames");
    let config = json!({"signing":{"mode":"unsigned"},
        "packs":{"use":["accessibility","design","rust-lint","typescript-lint"]}});
    let file = repo.path.join(".adlc/config.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, config.to_string()).unwrap();
    git(&repo.path, &["add", "-A"]);
    git(&repo.path, &["commit", "--no-gpg-sign", "-qm", "base"]);
    let remote = repo.path.join(".git/specialty-remote.git");
    git(
        &repo.path,
        &["init", "--bare", "-q", remote.to_str().unwrap()],
    );
    git(
        &repo.path,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&repo.path, &["push", "-q", "origin", "HEAD:master"]);
    git(&repo.path, &["fetch", "-q", "origin"]);
    git(&repo.path, &["remote", "set-head", "origin", "master"]);
    let engine =
        adlc_core::engine::Engine::new(repo.path.clone(), adlc_core::steps::signals_fixture());
    let mut request = json!({"id":1,"session":"specialty-test","op":"start","request":"Add a settings screen with a save button","replyBudget":true});
    if phased {
        request["replyPhases"] = json!(true);
    }
    let mut out = Vec::new();
    adlc_core::serve::serve(&engine, format!("{request}\n").as_bytes(), &mut out).unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let frames = &lines[..lines.len() - 1];
    let expected = if phased {
        vec![
            json!({"id":1,"replyTimeoutMs":20000,"stage":"git"}),
            json!({"id":1,"replyTimeoutMs":155000,"stage":"judge"}),
            json!({"id":1,"replyTimeoutMs":155000,"stage":"judge"}),
            json!({"id":1,"replyTimeoutMs":600000,"phase":"publication"}),
        ]
    } else {
        vec![
            json!({"id":1,"replyTimeoutMs":155000}),
            json!({"id":1,"replyTimeoutMs":600000,"phase":"publication"}),
        ]
    };
    assert_eq!(frames, expected, "{lines:?}");
    let last = lines.last().unwrap();
    assert_eq!(last["ok"], true, "{lines:?}");
    let saved = record_in(&repo.path, last["run"].as_str().unwrap());
    if phased {
        assert_eq!(saved["matched"][0]["from"], "judge", "{saved}");
        assert!(saved["judge"].is_string(), "{saved}");
    } else {
        assert_eq!(
            saved["unmatched"][0]["reason"],
            "no judge time left at start: only rules match a specialty; left out",
            "{saved}"
        );
    }
}

#[test]
fn phased_start_judges_specialties_before_publication() {
    judged_start_frames("phased_start_judges_specialties_before_publication", true);
}

#[test]
fn legacy_start_keeps_one_work_frame_before_publication() {
    judged_start_frames(
        "legacy_start_keeps_one_work_frame_before_publication",
        false,
    );
}
