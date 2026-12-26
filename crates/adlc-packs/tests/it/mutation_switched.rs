#![cfg(unix)]
//! The Rust pack's switched build with the real toolchain (contract, "Mutation: switched
//! build"): one small workspace proves a switched copy builds and runs real Cargo tests. The
//! rule branches are in `src/mutation/switched_tests.rs`, with a stand-in runner.
use adlc_packs::mutation::{mutate_reply, switch_verdict_reply};
use serde_json::{Value, json};
use std::{fs, path::Path};

/// A workspace where `base` has one function, `fee`, which two test targets run:
///
/// | Test target | Checks `fee` |
/// |---|---|
/// | `tests/fees.rs` | yes |
/// | `tests/other.rs` | no, it only calls `fee` |
///
/// A scratch workspace. The folder that a one-off reply keeps beside it goes with it.
struct Workspace(adlc_conformance::fixture::Scratch);

impl std::ops::Deref for Workspace {
    type Target = adlc_conformance::fixture::Scratch;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(beside(&self.0.path));
    }
}

/// The switched folder of a one-off reply: beside the repository, never in it.
fn beside(top: &Path) -> std::path::PathBuf {
    let mut beside = top.as_os_str().to_owned();
    beside.push(".adlc-switched");
    beside.into()
}

fn workspace(name: &str, source: &str, tests: &[(&str, &str)]) -> Workspace {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), name).unwrap();
    let top = &scratch.path;
    for dir in ["base/src", "base/tests", "solo/src"] {
        fs::create_dir_all(top.join(dir)).unwrap();
    }
    fs::write(
        top.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"base\", \"solo\"]\n",
    )
    .unwrap();
    let package = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
    };
    fs::write(top.join("base/Cargo.toml"), package("base")).unwrap();
    fs::write(top.join("solo/Cargo.toml"), package("solo")).unwrap();
    fs::write(
        top.join("solo/src/lib.rs"),
        "pub fn one() -> u32 {\n    1\n}\n",
    )
    .unwrap();
    fs::write(top.join("base/src/lib.rs"), source).unwrap();
    for (file, text) in tests {
        fs::write(top.join("base/tests").join(file), text).unwrap();
    }
    // The copy holds what Git lists, so the workspace is a repository of its own.
    fs::write(top.join(".gitignore"), "/target\n").unwrap();
    adlc_conformance::test_env::init_repo(top);
    Workspace(scratch)
}

const SOURCE: &str = "pub fn fee(weight: u32) -> u32 {
    if weight > 30 {
        9
    } else {
        4
    }
}
";

const FEES: &str = "#[test]\nfn heavy() {\n    assert_eq!(base::fee(31), 9);\n    assert_eq!(base::fee(30), 4);\n}\n";
const OTHER: &str = "#[test]\nfn calls() {\n    let _ = base::fee(31);\n}\n";

fn mutate(top: &Path) -> Value {
    let result = mutate_reply(
        &json!({"repo":top,"pack":"rust","testCommand":"cargo test","switched":true,
            "changed":[{"file":"base/src/lib.rs","lines":null}]}),
    );
    assert!(result["mutants"].is_array(), "{result}");
    result
}

/// One small real Cargo run: the workspace builds once, each test target is a unit, and each
/// mutant is decided by the test that reaches it. The builder's source stays untouched.
#[test]
fn rust_switched_build_decides_a_small_workspace() {
    let scratch = workspace(
        "switched-cargo",
        SOURCE,
        &[("fees.rs", FEES), ("other.rs", OTHER)],
    );
    let file = scratch.path.join("base/src/lib.rs");
    let written = fs::metadata(&file).unwrap().modified().unwrap();
    let result = mutate(&scratch.path);
    assert_eq!(result["switched"]["status"], "ready", "{result}");
    let saved = &result["switched"]["commands"]["cargo test -p base"];
    let mut units = serde_json::from_value::<Vec<Vec<String>>>(saved["units"].clone()).unwrap();
    units.sort();
    assert_eq!(
        units,
        [
            vec!["--lib".to_owned()],
            vec!["--test".to_owned(), "fees".to_owned()],
            vec!["--test".to_owned(), "other".to_owned()],
        ]
    );
    assert_eq!(saved["baseline"]["passed"], true, "{saved}");
    assert_eq!(saved["baseline"]["wholeCommand"], false, "{saved}");
    assert_eq!(saved["reach"]["complete"], true, "{saved}");
    let mutants = result["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty(), "{result}");
    // Every mutant stands behind its switch and was decided on the copy.
    assert!(
        mutants
            .iter()
            .all(|mutant| mutant["path"] == "switch" && mutant.get("classicReason").is_none()),
        "{result}"
    );
    assert!(mutants.iter().any(|mutant| mutant["outcome"] == "killed"));
    assert_eq!(fs::read_to_string(&file).unwrap(), SOURCE);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), written);
    // The one-off reply keeps its switched folder beside the repository, never in it.
    assert!(beside(&scratch.path).join("switched.json").is_file());
    assert!(
        beside(&scratch.path)
            .join("switched/src/base/src/lib.rs")
            .is_file()
    );
    assert!(!scratch.path.join("switched.json").exists());
    assert!(!scratch.path.join("switched").exists());
}

#[test]
fn switch_verdict_vectors_pass() {
    let vectors = include_str!("../../../../conformance/vectors/mutator/switch-verdict.jsonl");
    let mut seen = 0;
    for line in vectors.lines() {
        let vector: Value = serde_json::from_str(line).unwrap();
        let reply = switch_verdict_reply(&vector);
        let expect = &vector["expect"];
        assert_eq!(reply["id"], vector["id"]);
        assert_eq!(reply["outcome"], expect["outcome"], "{}", vector["id"]);
        assert_eq!(
            reply["path"],
            expect.get("path").cloned().unwrap_or(Value::Null),
            "{}",
            vector["id"]
        );
        assert_eq!(reply["runs"], expect["runs"], "{}", vector["id"]);
        seen += 1;
    }
    assert!(seen >= 12);
}
