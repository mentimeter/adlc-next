//! Contract 7.2, new test files: the planner brief lists only the test-file globs of the
//! packs in use.
use crate::fixture;
use adlc_conformance::core::{self, Serve};
use adlc_conformance::model_stub::Stub;
use serde_json::{Value, json};
use std::time::Duration;

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    // The signal judge answers through the harness at start: a behavior change, and a clear request.
    let answer = (op == "start").then(core::behavior_change_verdict);
    core::HarnessJudge::answering(answer).ask(serve, input, Duration::from_secs(90))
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
    let stub = Stub::start(vec![]);
    let key = ["synthetic", "key"].join("-");
    let gateway = adlc_conformance::core::loopback_gateway(&repo.0.join(".git"), &stub.url());
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (gateway[0].0, &gateway[0].1),
            (gateway[1].0, &gateway[1].1),
            ("AI_GATEWAY_API_KEY", &key),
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
