//! Contract 7.2: test-first names changes it cannot commit.
use adlc_conformance::core::{self, Serve};
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::time::Duration;
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    serve
        .ask(&input.to_string(), Duration::from_secs(90))
        .unwrap()
}

#[test]
fn test_first_out_of_scope_refusal_contract() {
    let Some(bin) = core::bin_or_skip("test_first_out_of_scope_refusal_contract") else {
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
    let stub = Stub::start(vec![Response::json(
        200,
        json!({"model":"synthetic/judge","choices":[{"message":{"content":verdict.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
    )]);
    let key = ["synthetic", "key"].join("-");
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (adlc_models::GatewayProvider::BASE_ENV, &stub.url()),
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
    let folder = format!(".adlc/changes/{run}");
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
        include_str!("../../adlc-ticket/tests/fixtures/specs/good.md"),
    )
    .unwrap();
    let first = ask(&mut serve, "done", json!({}));
    assert_eq!(first["refusal"]["code"], "uncommitted-changes", "{first}");
    fixture::git(&repo.0, &["add", "--", &folder]);
    fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    let planned = ask(&mut serve, "done", json!({}));
    assert_eq!(planned["step"], "test-first", "{planned}");
    std::fs::write(repo.0.join("Cargo.lock"), "generated\n").unwrap();
    let reply = ask(&mut serve, "done", json!({}));
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        "Cannot record `test-first`: changes outside this step's commit scope: Cargo.lock.",
        "{reply}"
    );
    assert_eq!(
        reply["refusal"]["next"],
        "This step cannot commit these paths, and done may create them again. Tell the owner: stop the run, then on the base branch commit these files or add them to a committed .gitignore, and start again.",
        "{reply}"
    );
}
