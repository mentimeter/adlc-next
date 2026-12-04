//! Contract 7.2, new test files: the planner brief lists only the test-file globs of the
//! packs in use.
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
fn test_plan_paths_in_use_contract() {
    let Some(bin) = core::bin_or_skip("test_plan_paths_in_use_contract") else {
        return;
    };
    // A TypeScript project with no Rust file.
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::create_dir_all(repo.0.join("src")).unwrap();
    repo.commit("package.json", "{\"name\":\"sum\"}\n");
    repo.commit(
        "src/sum.ts",
        "export const sum = (a: number, b: number) => a + b;\n",
    );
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
    let started = ask(&mut serve, "start", json!({"request":"Add a sum helper"}));
    assert_eq!(started["step"], "plan", "{started}");
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains("New tests only in `**/*.test.ts`,"),
        "{brief}"
    );
    assert!(!brief.contains(".rs`"), "{brief}");
}
