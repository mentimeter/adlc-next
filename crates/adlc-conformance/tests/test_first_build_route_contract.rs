//! Contract §4, new test files, and 11.1, inline test modules: a file that a test needs and
//! that `test-first` may not write lands at `build`, and the `test-first` packet lists a
//! file with an inline test module apart from the whole test files.
use adlc_conformance::core::{self, Serve};
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::time::Duration;
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

const SCHEMA: &str = "crates/vector-support/src/schema.rs";

fn ask(serve: &mut Serve, op: &str, mut input: Value) -> Value {
    input["id"] = json!(op);
    input["session"] = json!("conformance");
    input["op"] = json!(op);
    serve
        .ask(&input.to_string(), Duration::from_secs(90))
        .unwrap()
}

/// A Rust repository whose test-support crate keeps a schema beside its inline tests.
fn repo() -> fixture::Repo {
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::create_dir_all(repo.0.join("crates/vector-support/src")).unwrap();
    repo.commit(
        SCHEMA,
        "pub const ROWS: usize = 1;\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn rows() {\n        assert_eq!(super::ROWS, 1);\n    }\n}\n",
    );
    repo.commit(
        "crates/vector-support/src/plain.rs",
        "pub const NAME: &str = \"synthetic\";\n",
    );
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    repo
}

#[test]
fn the_planner_brief_sends_a_schema_to_build() {
    let Some(bin) = core::bin_or_skip("the_planner_brief_sends_a_schema_to_build") else {
        return;
    };
    let repo = repo();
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
    let started = ask(&mut serve, "start", json!({"request":"Add a vector row"}));
    assert_eq!(started["step"], "plan", "{started}");
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains("Schemas/non-test files tests need: ### Changes; build adds them.")
            || brief.contains("Build adds schemas/code."),
        "{brief}"
    );
}

#[test]
fn the_test_first_packet_lists_test_module_files_apart() {
    let Some(bin) = core::bin_or_skip("the_test_first_packet_lists_test_module_files_apart") else {
        return;
    };
    let repo = repo();
    let mut serve =
        Serve::start_with_env(&bin, &repo.0, &[("ADLC_NEXT_STEP_TABLE", "build-steps")]).unwrap();
    let packet = ask(&mut serve, "start", json!({"request":"Add a vector row"}));
    assert_eq!(packet["step"], "test-first", "{packet}");
    // `mayWrite` holds only whole test files.
    assert_eq!(
        packet["mayWrite"],
        json!(["**/tests.rs", "**/tests/**/*.rs", "tests/**/*.rs"]),
        "{packet}"
    );
    // The file with a test module is listed apart. The file without one is in no list.
    assert_eq!(packet["mayWriteTestModules"], json!([SCHEMA]), "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .contains("In a `mayWriteTestModules` file, change only its test modules"),
        "{packet}"
    );
    let brief = packet["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains(
            "Build adds a schema, protected file or code that a test needs: let the test fail on it."
        ) || brief.contains("Build adds schemas/protected files/code."),
        "{brief}"
    );
    // The guard still lets the builder reach the test module, and nothing else in the crate.
    for (path, decision) in [
        (SCHEMA, "allow"),
        ("crates/vector-support/src/plain.rs", "deny"),
    ] {
        let reply = ask(
            &mut serve,
            "tool-before",
            json!({"tool":"write","args":{"filePath":path,"content":"x"}}),
        );
        assert_eq!(reply["decision"], decision, "{path}: {reply}");
    }
    let denied = ask(
        &mut serve,
        "tool-before",
        json!({"tool":"write","args":{"filePath":"crates/vector-support/src/plain.rs","content":"x"}}),
    );
    assert!(
        denied["next"]
            .as_str()
            .unwrap_or_default()
            .contains("So does a schema, a protected file or other code that a test needs."),
        "{denied}"
    );
}
