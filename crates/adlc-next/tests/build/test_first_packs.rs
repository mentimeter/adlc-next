//! The planner brief and the test-first packet name only the packs a repository uses.
use crate::support;
use adlc::{engine::Engine, steps};
use serde_json::{Value, json};
use std::path::Path;

const SESSION: &str = "packs-in-use";
const FORMAT: &str = "Format the test files before committing";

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
    let subject = if path.starts_with(".adlc/changes/") {
        "chore(plan): synthetic fixture"
    } else {
        "Synthetic fixture"
    };
    git(top, &["commit", "-qm", subject, "--", path]);
}

fn ask(engine: &Engine, op: &str) -> Value {
    support::handle(
        engine,
        &json!({"session":SESSION,"op":op,"request":"Export rows as readable text"}),
    )
}

const CONFIG: &str = ".adlc/config.json";

/// A committed repository that holds `files` and a test command. The keys of a
/// `.adlc/config.json` entry in `files` join the config.
fn repo(label: &str, files: &[(&str, &str)]) -> adlc_conformance::fixture::Scratch {
    let scratch = support::scratch_repo(label);
    let top = &scratch.path;
    let mut config = json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},"testFirst":{"mode":"on"}});
    for (path, text) in files {
        if *path == CONFIG {
            let extra: Value = serde_json::from_str(text).unwrap();
            config
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            continue;
        }
        let path = top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    std::fs::create_dir(top.join(".adlc")).unwrap();
    std::fs::write(top.join(CONFIG), config.to_string()).unwrap();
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
    let run_folder = adlc_evidence::run_folder::name(run, None);
    support::planning::write_plan(top, run);
    commit(top, &format!(".adlc/changes/{run_folder}"));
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
fn a_typescript_only_repository_gets_only_typescript_test_globs_and_its_format_check() {
    // The `repositoryChecks` of the config, if any, and whether the test-first texts ask to
    // format the test files.
    let format = json!({"name":"format","kind":"format","command":"node fmt.mjs {files}"});
    let plain = json!({"name":"owners","command":"node owners.mjs {files}"});
    for (checks, formats) in [(None, false), (Some(format), true), (Some(plain), false)] {
        let config = checks.map(|check| json!({"repositoryChecks": [check]}).to_string());
        let mut files = vec![
            ("package.json", "{\"name\":\"synthetic\"}\n"),
            (
                "src/sum.ts",
                "export const sum = (a: number, b: number) => a + b;\n",
            ),
        ];
        files.extend(config.as_deref().map(|text| (CONFIG, text)));
        let (plan, test_first) = packets("packs-in-use-typescript", &files);
        let brief = plan["dispatch"]["brief"].as_str().unwrap();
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
            assert_eq!(text.contains(FORMAT), formats, "{config:?}: {text}");
        }
    }
}

#[test]
fn a_rust_only_repository_gets_only_rust_test_globs_and_no_pack_formatter() {
    let (_plan, test_first) = packets(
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
    assert_eq!(
        test_first["mayWrite"],
        json!(["**/tests.rs", "**/tests/**/*.rs", "tests/**/*.rs"]),
        "{test_first}"
    );
    for text in texts(&test_first) {
        assert!(!text.contains(FORMAT), "{text}");
    }
}

#[test]
fn the_planner_and_test_first_briefs_send_a_schema_to_build() {
    let (_plan, test_first) = packets(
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
    let brief = test_first["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains(
            "Build adds a schema, protected file or code that a test needs: let the test fail on it."
        ) || brief.contains("Build adds schemas/protected files/code."),
        "{brief}"
    );
}
