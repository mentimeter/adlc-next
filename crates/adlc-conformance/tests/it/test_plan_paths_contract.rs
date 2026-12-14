//! Contract 7.2, new test files: the planner brief names the test-file globs, and `plan`
//! refuses a test plan that puts a new test where test-first may not write.
use crate::fixture;
use adlc_conformance::core::{self, Serve};
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::time::Duration;

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    serve
        .ask(&input.to_string(), Duration::from_secs(90))
        .unwrap()
}

const SPEC: &str = "# Add numbers

## Intent
Add two numbers.

## Done when
The sum of two numbers is returned.

## Out of scope
- Overflow handling.

---

## Appendix

### Test plan
- One unit test for the sum. Test: `{test}`

### Checks
Check 1: `git --version`
";

#[test]
fn test_plan_paths_contract() {
    let Some(bin) = core::bin_or_skip("test_plan_paths_contract") else {
        return;
    };
    // A Rust crate whose tests are inline, in `src/lib.rs`.
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::create_dir_all(repo.0.join("src")).unwrap();
    repo.commit(
        "Cargo.toml",
        "[package]\nname = \"sum\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    repo.commit(
        "src/lib.rs",
        "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(super::add(1, 2), 3);\n    }\n}\n",
    );
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short","dataFiles":["vectors/*.jsonl"]}}"#,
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
    let started = ask(&mut serve, "start", json!({"request":"Add a sum helper"}));
    assert_eq!(started["step"], "plan", "{started}");
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains("New tests only in `tests/**/*.rs`,`**/tests/**/*.rs`,`**/tests.rs`"),
        "{brief}"
    );
    assert!(
        brief.contains("### Test plan\n<Test: `<path>` each;"),
        "{brief}"
    );
    let run = started["run"].as_str().unwrap();
    let folder = format!(".adlc/changes/{run}");
    let change = repo.0.join(&folder);
    std::fs::create_dir_all(&change).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    let commit_plan = || {
        fixture::git(&repo.0, &["add", "--", &folder]);
        fixture::git(&repo.0, &["commit", "-qm", "Synthetic plan", "--", &folder]);
    };

    // The inline test module is not a path test-first may write: fail closed at plan.
    std::fs::write(change.join("spec.md"), SPEC.replace("{test}", "src/lib.rs")).unwrap();
    commit_plan();
    let refused = ask(&mut serve, "done", json!({}));
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(message.contains("`src/lib.rs`"), "{refused}");
    assert!(message.contains("test-first may not write it"), "{refused}");
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("`tests/**/*.rs`,`**/tests/**/*.rs`,`**/tests.rs`"),
        "{refused}"
    );
    // An existing unit test module belongs under ## Changed tests, not on a Test: line.
    assert!(next.contains("`#[cfg(test)]` module"), "{refused}");
    assert!(
        next.contains("list it under ## Changed tests with a reason"),
        "{refused}"
    );

    // A child test module matches `**/tests.rs`, and test-first writes test data with its
    // test, so the plan passes.
    std::fs::write(
        change.join("spec.md"),
        SPEC.replace("{test}", "src/tests.rs` Test: `vectors/sum.jsonl"),
    )
    .unwrap();
    commit_plan();
    // The core then updates the run fields in ticket.json for the planner to commit.
    let fields = ask(&mut serve, "done", json!({}));
    assert_eq!(fields["refusal"]["code"], "uncommitted-changes", "{fields}");
    commit_plan();
    let planned = ask(&mut serve, "done", json!({}));
    assert_eq!(planned["step"], "premortem", "{planned}");
    let planned = ask(&mut serve, "done", json!({}));
    assert_eq!(planned["step"], "test-first", "{planned}");
}
