//! Contract 6: the build step texts say that the checks at done are the core's own runs.
use crate::fixture;
use adlc_conformance::core::{self, Serve};
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::time::Duration;

const NOTE: &str = "The checks at done are the core's own runs, not yours. Owner or project rules about what you run locally do not apply to them and are no reason to delay done.";

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    serve
        .ask(&input.to_string(), Duration::from_secs(90))
        .unwrap()
}

#[test]
fn done_checks_note_contract() {
    let Some(bin) = core::bin_or_skip("done_checks_note_contract") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    let verdict = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"Synthetic behavior change"},
        {"signal":"unclear-request","verdict":"none","reason":"Synthetic request is clear"}
    ]});
    let stub = Stub::start(vec![
        Response::json(
            200,
            json!({"model":"synthetic/judge","choices":[{"message":{"content":verdict.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
        ),
        // The behavior change runs one premortem call after planning.
        Response::json(200, adlc_conformance::core::premortem_completion()),
    ]);
    let key = ["synthetic", "key"].join("-");
    let gateway = adlc_conformance::core::loopback_gateway(&repo.0.join(".git"), &stub.url());
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (gateway[0].0, &gateway[0].1),
            (gateway[1].0, &gateway[1].1),
            (adlc_models::ApiKey::ENV, &key),
        ],
    )
    .unwrap();
    let started = ask(
        &mut serve,
        "start",
        json!({"request":"Export synthetic rows"}),
    );
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let folder = format!(".adlc/changes/{run_folder}");
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
    )
    .unwrap();
    // The first done updates the run fields of the plan files, so commit after it.
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    let planned = ask(&mut serve, "done", json!({}));
    assert_eq!(planned["step"], "premortem", "{planned}");
    let planned = ask(&mut serve, "done", json!({}));
    assert_eq!(planned["step"], "test-first", "{planned}");
    for text in [&planned["instruction"], &planned["dispatch"]["brief"]] {
        let text = text.as_str().unwrap_or_else(|| panic!("{planned}"));
        assert!(text.contains(NOTE), "missing the done checks note: {text}");
    }
}
