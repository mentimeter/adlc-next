//! Recommendation and away-answer contract checks shared with ADLC's tests.
use crate::core::Serve;
use crate::repo as fixture;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

fn ask(serve: &mut Serve, id: &mut u32, op: &str, mut extra: Value) -> Value {
    *id += 1;
    extra["id"] = json!(*id);
    extra["session"] = json!("owner");
    extra["op"] = json!(op);
    serve
        .ask(&extra.to_string(), Duration::from_secs(10))
        .unwrap()
}

pub fn recommendation_rule_and_status(bin: &Path) {
    let cases = [
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}]}),
            Some("recommended is missing"),
        ),
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":["CSV","TSV"]}),
            Some("more than one"),
        ),
        (
            json!({"options":[{"label":"CSV","effect":"Rows use commas."},{"label":"CSV","effect":"Rows use commas too."}],"recommended":"CSV"}),
            Some("must match exactly one option"),
        ),
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"JSON"}),
            Some("must match exactly one option"),
        ),
        (json!({"options":[]}), Some("recommended is missing")),
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"first\nsecond"}),
            Some("reason must be one non-empty line"),
        ),
        (
            json!({"options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV"}),
            None,
        ),
    ];
    for (mut question, refusal) in cases {
        let repo = fixture::Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        repo.commit(
            ".adlc/config.json",
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
        );
        let settings = repo.0.join(".git/personal.json");
        std::fs::write(&settings, r#"{"owner":{"away":"5m"}}"#).unwrap();
        let mut serve = Serve::start_with_env(
            bin,
            &repo.0,
            &[
                ("ADLC_NEXT_STEP_TABLE", "builtin"),
                ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ],
        )
        .unwrap();
        let mut id = 0;
        let started = ask(
            &mut serve,
            &mut id,
            "start",
            json!({"request":"Export synthetic rows"}),
        );
        let run = started["run"].as_str().unwrap();
        let run_folder = adlc_base::run_folder::name(run, None);
        let folder = format!(".adlc/changes/{run_folder}");
        let change = repo.0.join(&folder);
        std::fs::create_dir_all(&change).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(run);
        ticket["decisions"] = json!([]);
        std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(
            change.join("spec.md"),
            include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md"),
        )
        .unwrap();
        question["id"] = json!("D1");
        question["text"] = json!("Which format?");
        if question.get("reason").is_none() {
            question["reason"] = json!("Keeps rows portable.");
        }
        std::fs::write(change.join("questions.json"), json!([question]).to_string()).unwrap();
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(
            &repo.0,
            &[
                "commit",
                "-qm",
                "chore(plan): synthetic plan",
                "--",
                &folder,
            ],
        );
        let mut reply = ask(&mut serve, &mut id, "done", json!({}));
        if reply["refusal"]["code"] == "uncommitted-changes" {
            fixture::git(&repo.0, &["add", "--", &folder]);
            fixture::git(
                &repo.0,
                &[
                    "commit",
                    "-qm",
                    "chore(plan): synthetic run fields",
                    "--",
                    &folder,
                ],
            );
            reply = ask(&mut serve, &mut id, "done", json!({}));
        }
        assert_eq!(reply["step"], "questions", "{reply}");
        if let Some(reason) = refusal {
            let reply = ask(&mut serve, &mut id, "done", json!({}));
            assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
            let message = reply["refusal"]["message"].as_str().unwrap();
            assert!(
                message.contains("Question D1") && message.contains(reason),
                "{reply}"
            );
            assert!(
                reply["refusal"]["next"]
                    .as_str()
                    .unwrap()
                    .contains("recommended")
            );
        } else {
            assert_eq!(reply["questions"][0]["recommended"], "CSV");
            let state_path = repo.0.join(format!(".git/adlc-next/runs/{run}/state.json"));
            let mut state: Value =
                serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
            state["asked"]["D1"] = json!(1);
            std::fs::write(&state_path, state.to_string()).unwrap();
            let reply = ask(&mut serve, &mut id, "status", json!({}));
            let answer = &reply["awayAnswers"][0];
            assert_eq!(answer["question"], "D1");
            assert_eq!(answer["text"], "CSV");
            assert_eq!(answer["by"], "away");
            assert!(answer["at"].as_u64().unwrap() > 1);
        }
    }
}
