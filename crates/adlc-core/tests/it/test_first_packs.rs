//! The planner brief and the test-first packet name only the packs a repository uses.
use crate::support;
use adlc_core::{engine::Engine, steps};
use serde_json::{Value, json};
use std::path::Path;

const SESSION: &str = "packs-in-use";
const FORMAT: &str = "Format the test files with the pack's formatter";

fn git(top: &Path, args: &[&str]) {
    let out = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn commit(top: &Path, path: &str) {
    git(top, &["add", "--", path]);
    git(top, &["commit", "-qm", "Synthetic fixture", "--", path]);
}

fn ask(engine: &Engine, op: &str) -> Value {
    support::handle(
        engine,
        &json!({"session":SESSION,"op":op,"request":"Export rows as readable text"}),
    )
}

/// A committed repository that holds `files` and a test command.
fn repo(label: &str, files: &[(&str, &str)]) -> adlc_conformance::fixture::Scratch {
    let scratch = support::scratch_repo(label);
    let top = &scratch.path;
    for (path, text) in files {
        let path = top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    std::fs::create_dir(top.join(".adlc")).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}).to_string(),
    )
    .unwrap();
    commit(top, ".");
    scratch
}

/// The plan and test-first packets of runs in a repository that holds `files`.
fn packets(label: &str, files: &[(&str, &str)]) -> (Value, Value) {
    let planning = repo(label, files);
    let plan = ask(
        &Engine::new(planning.path.clone(), steps::planning()),
        "start",
    );
    assert_eq!(plan["step"], "plan", "{plan}");

    let build = repo(&format!("{label}-build"), files);
    let top = &build.path;
    let engine = Engine::new(top.clone(), steps::build_steps());
    let start = ask(&engine, "start");
    let run = start["run"].as_str().unwrap_or_else(|| panic!("{start}"));
    support::planning::write_plan(top, run);
    commit(top, &format!(".adlc/changes/{run}"));
    let test_first = ask(&engine, "next");
    assert_eq!(test_first["step"], "test-first", "{test_first}");
    (plan, test_first)
}

fn texts(packet: &Value) -> [&str; 2] {
    [
        packet["instruction"].as_str().unwrap(),
        packet["dispatch"]["brief"].as_str().unwrap(),
    ]
}

#[test]
fn a_typescript_only_repository_gets_only_typescript_test_globs() {
    let (plan, test_first) = packets(
        "packs-in-use-typescript",
        &[
            ("package.json", "{\"name\":\"synthetic\"}\n"),
            (
                "src/sum.ts",
                "export const sum = (a: number, b: number) => a + b;\n",
            ),
        ],
    );
    let brief = plan["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains("New tests only in `**/*.test.ts`,"),
        "{brief}"
    );
    assert!(!brief.contains(".rs`"), "{brief}");
    let may_write: Vec<&str> = test_first["mayWrite"]
        .as_array()
        .unwrap()
        .iter()
        .map(|glob| glob.as_str().unwrap())
        .collect();
    assert!(may_write.contains(&"**/*.test.ts"), "{test_first}");
    assert!(
        may_write.iter().all(|glob| !glob.ends_with(".rs")),
        "{test_first}"
    );
    for text in texts(&test_first) {
        assert!(!text.contains(FORMAT), "{text}");
        assert!(!text.contains("format checks"), "{text}");
    }
}

#[test]
fn a_rust_only_repository_gets_only_rust_test_globs_and_the_formatter() {
    let (plan, test_first) = packets(
        "packs-in-use-rust",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"sum\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "src/lib.rs",
                "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
            ),
        ],
    );
    let brief = plan["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains("New tests only in `tests/**/*.rs`,`**/tests/**/*.rs`,`**/tests.rs`."),
        "{brief}"
    );
    assert_eq!(
        test_first["mayWrite"],
        json!(["**/tests.rs", "**/tests/**/*.rs", "tests/**/*.rs"]),
        "{test_first}"
    );
    for text in texts(&test_first) {
        assert!(text.contains(FORMAT), "{text}");
    }
}

#[test]
fn a_repository_without_test_modules_gets_no_test_module_list() {
    let (_, test_first) = packets(
        "no-test-module-list",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"sum\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "src/lib.rs",
                "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
            ),
        ],
    );
    assert!(
        test_first.get("mayWriteTestModules").is_none(),
        "{test_first}"
    );
    assert!(
        !test_first["instruction"]
            .as_str()
            .unwrap()
            .contains("mayWriteTestModules"),
        "{test_first}"
    );
}

#[test]
fn the_planner_and_test_first_briefs_send_a_schema_to_build() {
    let (plan, test_first) = packets(
        "briefs-name-the-build-route",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"sum\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "src/lib.rs",
                "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
            ),
        ],
    );
    let brief = plan["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains("Schemas/non-test files tests need: ### Changes; build adds them."),
        "{brief}"
    );
    let brief = test_first["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains(
            "Build adds a schema, protected file or code that a test needs: let the test fail on it."
        ) || brief.contains("Build adds schemas/protected files/code."),
        "{brief}"
    );
}
