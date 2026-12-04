#![cfg(unix)]
//! The Rust pack's switched build with the real toolchain (contract, "Mutation: switched
//! build"): one build of every mutant in a private copy, then one test run for each mutant.
use adlc_packs::mutation::{mutate_reply, switch_verdict_reply};
use serde_json::{Value, json};
use std::{fs, path::Path, sync::OnceLock};

const RELATED: &str = "cargo test -p base";

/// A workspace where `base` has these functions:
///
/// | Code | Run by |
/// |---|---|
/// | `fee` | `tests/fees.rs`, which checks it |
/// | `unused` | no test |
/// | `rate` | `tests/weak.rs`, which checks nothing, and a documentation test, which does |
/// | `LIMIT` | no test. It is a constant, so it is no executable code |
/// | `sized` | no test. A switch in its array length does not compile |
/// | `cleared` | a program that `tests/child.rs` starts with a cleared environment |
/// | `ordered` | `tests/order.rs`, in a test that fails when it runs alone |
fn workspace(
    name: &str,
    source: &str,
    tests: &[(&str, &str)],
) -> adlc_conformance::fixture::Scratch {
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
    scratch
}

const SOURCE: &str = "pub fn fee(weight: u32) -> u32 {
    if weight > 30 {
        return 9;
    }
    4
}

pub fn unused(n: u32) -> u32 {
    if n > 3 {
        return 1;
    }
    2
}

/// ```
/// assert_eq!(base::rate(3), 6);
/// ```
pub fn rate(n: u32) -> u32 {
    n * 2
}

pub const LIMIT: u32 = 3 + 4;

pub fn sized() -> usize {
    let buffer = [0u8; 4];
    buffer.len()
}

pub fn cleared(n: u32) -> u32 {
    n + 5
}

pub fn ordered(n: u32) -> u32 {
    n + 7
}
";
const FEE: std::ops::RangeInclusive<u64> = 1..=6;
const UNUSED: std::ops::RangeInclusive<u64> = 8..=13;
const RATE: std::ops::RangeInclusive<u64> = 18..=20;
const LIMIT: std::ops::RangeInclusive<u64> = 22..=22;
const SIZED: std::ops::RangeInclusive<u64> = 25..=25;
const CLEARED: std::ops::RangeInclusive<u64> = 29..=31;
const ORDERED: std::ops::RangeInclusive<u64> = 33..=35;

const FEES: &str = "#[test]\nfn heavy() {\n    assert_eq!(base::fee(31), 9);\n    assert_eq!(base::fee(30), 4);\n}\n";
const WEAK: &str = "#[test]\nfn calls() {\n    let _ = base::rate(3);\n}\n";
/// `parent` starts this test program again, without any environment variable, to run `inner`.
/// The program's output is not shown, so only `parent` reports a result.
const CHILD: &str = "#[test]
fn parent() {
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([\"--ignored\", \"--exact\", \"inner\"])
        .env_clear()
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
#[ignore]
fn inner() {
    assert_eq!(base::cleared(1), 6);
}
";
/// `needs_first` passes only in a program that also runs `a_first`. Alone it fails, with or
/// without a mutant.
const ORDER: &str = "use std::sync::atomic::{AtomicBool, Ordering};
static READY: AtomicBool = AtomicBool::new(false);

#[test]
fn a_first() {
    READY.store(true, Ordering::SeqCst);
}

#[test]
fn needs_first() {
    for _ in 0..40 {
        if READY.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(READY.load(Ordering::SeqCst));
    assert_eq!(base::ordered(1), 8);
}
";

fn mutate(top: &Path) -> Value {
    let result = mutate_reply(
        &json!({"repo":top,"pack":"rust","testCommand":"cargo test","switched":true,
            "changed":[{"file":"base/src/lib.rs","lines":null}]}),
    );
    assert!(result["mutants"].is_array(), "{result}");
    result
}

/// One mutation run of every line of `base`, shared by the tests.
fn result() -> &'static Value {
    static RESULT: OnceLock<Value> = OnceLock::new();
    RESULT.get_or_init(|| {
        let scratch = workspace(
            "switched-cargo",
            SOURCE,
            &[
                ("fees.rs", FEES),
                ("weak.rs", WEAK),
                ("child.rs", CHILD),
                ("order.rs", ORDER),
            ],
        );
        let result = mutate(&scratch.path);
        assert_eq!(result["switched"]["status"], "ready", "{result}");
        result
    })
}

/// The mutants of `result` on the given lines.
fn on_lines(result: &Value, lines: std::ops::RangeInclusive<u64>) -> Vec<&Value> {
    let found = result["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| lines.contains(&m["line"].as_u64().unwrap()))
        .collect::<Vec<_>>();
    assert!(!found.is_empty(), "{result}");
    found
}

fn has_switch(result: &Value, mutant: &Value) -> bool {
    result["switched"]["numbers"][mutant["id"].as_str().unwrap()].is_u64()
}

#[test]
fn rust_mutants_are_built_once_and_decided_by_the_tests_that_reach_them() {
    let result = result();
    let record = &result["switched"];
    let saved = &record["commands"][RELATED];
    // The copy was built once, and each test target is one unit.
    let mut units = serde_json::from_value::<Vec<Vec<String>>>(saved["units"].clone()).unwrap();
    units.sort();
    assert_eq!(
        units,
        [
            vec!["--lib".to_owned()],
            vec!["--test".to_owned(), "child".to_owned()],
            vec!["--test".to_owned(), "fees".to_owned()],
            vec!["--test".to_owned(), "order".to_owned()],
            vec!["--test".to_owned(), "weak".to_owned()],
        ]
    );
    assert_eq!(saved["baseline"]["passed"], true);
    assert!(
        saved["reach"]["units"]
            .as_array()
            .unwrap()
            .iter()
            .all(|unit| unit["passed"] == true),
        "{saved}"
    );
    // Each mutant of `fee` ran only `tests/fees.rs`, with the switch on, and that test
    // killed it. No mutant of `fee` was written into the source.
    for mutant in on_lines(result, FEE) {
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(mutant["path"], "switch", "{mutant}");
        assert_eq!(
            mutant["reach"],
            json!({"units":1,"complete":true,"command":"cargo test -p base --test fees"}),
            "{mutant}"
        );
        assert_eq!(mutant["stoppedAt"], "test heavy ... FAILED", "{mutant}");
        // The mutant keeps the full command and its test selection.
        assert_eq!(mutant["command"], RELATED, "{mutant}");
        assert_eq!(mutant["tests"], "related", "{mutant}");
        assert_eq!(mutant["syntaxCheck"]["status"], "not-run", "{mutant}");
        assert!(has_switch(result, mutant));
    }
}

#[test]
fn rust_mutant_that_no_test_reaches_survives_without_a_run() {
    let result = result();
    for mutant in on_lines(result, UNUSED) {
        assert_eq!(mutant["outcome"], "survived", "{mutant}");
        assert_eq!(mutant["path"], "switch", "{mutant}");
        assert_eq!(
            mutant["reach"],
            json!({"units":0,"complete":true}),
            "{mutant}"
        );
        // No command ran: a rebuild and a test run take far longer.
        assert!(mutant["ms"].as_u64().unwrap() < 50, "{mutant}");
    }
}

#[test]
fn rust_mutant_that_does_not_compile_behind_a_switch_runs_the_classic_way() {
    let result = result();
    let record = &result["switched"];
    // An array length is a constant, so a switch there does not compile. The syntax check
    // of the copy names the line, and the mutants of that line lose their switch.
    assert!(record["checks"].as_u64().unwrap() >= 2, "{record}");
    let sized = on_lines(result, SIZED);
    for mutant in &sized {
        let id = mutant["id"].as_str().unwrap();
        assert!(
            record["dropped"][id]
                .as_str()
                .is_some_and(|reason| reason.starts_with("does not compile behind a switch")),
            "{record}"
        );
        assert!(!has_switch(result, mutant));
        // The full command decided each of them on the builder's tree.
        assert_eq!(mutant["path"], "classic", "{mutant}");
        assert_eq!(mutant["command"], RELATED, "{mutant}");
        assert_eq!(mutant["tests"], "related", "{mutant}");
        assert!(mutant.get("reach").is_none(), "{mutant}");
    }
    // A longer array still compiles and no test sees it. A shorter one does too.
    assert!(
        sized.iter().any(|mutant| mutant["outcome"] == "survived"),
        "{result}"
    );
    assert_eq!(record["dropped"].as_object().unwrap().len(), sized.len());
}

#[test]
fn rust_mutant_outside_code_has_no_switch() {
    let result = result();
    for mutant in on_lines(result, LIMIT) {
        assert!(!has_switch(result, mutant), "{mutant}");
        assert!(result["switched"]["dropped"][mutant["id"].as_str().unwrap()].is_null());
        assert_eq!(mutant["path"], "classic", "{mutant}");
    }
}

#[test]
fn rust_mutant_that_a_documentation_test_reaches_is_not_decided_by_the_units() {
    let result = result();
    let reach = &result["switched"]["commands"][RELATED]["reach"];
    for mutant in on_lines(result, RATE) {
        // `tests/weak.rs` reaches the mutant, and so does a program that is no unit.
        let number = &result["switched"]["numbers"][mutant["id"].as_str().unwrap()];
        assert!(
            reach["outside"].as_array().unwrap().contains(number),
            "{reach}"
        );
        assert_eq!(
            mutant["reach"],
            json!({"units":1,"complete":false}),
            "{mutant}"
        );
        // Only `tests/weak.rs` would let it survive. The documentation test kills it, in
        // the full command on the builder's tree, because it cannot run alone by name.
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(mutant["path"], "classic", "{mutant}");
        assert_eq!(mutant["command"], RELATED, "{mutant}");
    }
}

#[test]
fn rust_test_that_fails_alone_without_the_mutant_cannot_kill_on_the_switched_build() {
    let result = result();
    for mutant in on_lines(result, ORDERED) {
        // `needs_first` fails with the switch on, and again alone. But it also fails alone
        // with the switch off, so the switched build proves nothing.
        assert_eq!(
            mutant["reach"],
            json!({"units":1,"complete":true,"command":"cargo test -p base --test order"}),
            "{mutant}"
        );
        assert!(has_switch(result, mutant));
        assert_eq!(mutant["path"], "classic", "{mutant}");
        // The full command, where `a_first` runs too, decided it.
        assert_eq!(mutant["command"], RELATED, "{mutant}");
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
    }
}

#[test]
fn rust_child_with_a_cleared_environment_reads_the_switch_and_the_whole_command_decides() {
    let result = result();
    let reach = &result["switched"]["commands"][RELATED]["reach"];
    for mutant in on_lines(result, CLEARED) {
        // The program without the variable reported the mutant without a test unit.
        let number = &result["switched"]["numbers"][mutant["id"].as_str().unwrap()];
        assert!(
            reach["unattributed"].as_array().unwrap().contains(number),
            "{reach}"
        );
        assert_eq!(
            mutant["reach"],
            json!({"units":0,"complete":false}),
            "{mutant}"
        );
        // That program read the active mutant from the file, so `parent` failed in the
        // whole command on the copy.
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(mutant["path"], "switch-whole", "{mutant}");
        assert_eq!(mutant["command"], RELATED, "{mutant}");
        assert_eq!(mutant["tests"], "related", "{mutant}");
        assert_eq!(mutant["stoppedAt"], "test parent ... FAILED", "{mutant}");
    }
}

#[test]
fn rust_switched_path_never_writes_the_source() {
    let source = "pub fn fee(weight: u32) -> u32 {\n    if weight > 30 {\n        return 9;\n    }\n    4\n}\n\npub fn unused(n: u32) -> u32 {\n    n + 1\n}\n";
    let scratch = workspace("switched-cargo-clean", source, &[("fees.rs", FEES)]);
    let file = scratch.path.join("base/src/lib.rs");
    let written = fs::metadata(&file).unwrap().modified().unwrap();
    let result = mutate(&scratch.path);
    assert_eq!(result["switched"]["status"], "ready", "{result}");
    assert!(result["switched"]["dropped"].is_null(), "{result}");
    let mutants = result["mutants"].as_array().unwrap();
    assert!(mutants.len() > 10);
    // Every mutant was decided on the copy: kills by the test and survivors without one.
    assert!(
        mutants.iter().all(|mutant| mutant["path"] == "switch"),
        "{result}"
    );
    assert!(mutants.iter().any(|mutant| mutant["outcome"] == "killed"));
    assert!(mutants.iter().any(|mutant| mutant["outcome"] == "survived"));
    assert_eq!(fs::read_to_string(&file).unwrap(), source);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), written);
    // The one-off reply leaves no switched folder behind.
    let mut beside = scratch.path.clone().into_os_string();
    beside.push(".adlc-switched");
    assert!(!Path::new(&beside).exists());
}

/// `inside` passes only when the nearest folder with `.git` above the package is the root of
/// its workspace, as a Git reader that looks for the clone of its working folder needs.
const CLONE: &str = "#[test]
fn inside() {
    let package = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\"));
    let top = package.ancestors().find(|dir| dir.join(\".git\").exists());
    assert_eq!(top, package.parent());
    assert!(package.join(\"../.git/HEAD\").is_file());
    assert_eq!(base::fee(31), 9);
}
";

#[test]
fn rust_tests_that_need_a_git_clone_pass_on_the_copy() {
    let source = "pub fn fee(weight: u32) -> u32 {\n    if weight > 30 {\n        return 9;\n    }\n    4\n}\n";
    let scratch = workspace("switched-cargo-clone", source, &[("clone.rs", CLONE)]);
    let result = mutate(&scratch.path);
    let record = &result["switched"];
    assert_eq!(record["status"], "ready", "{result}");
    // The test program passed alone on the copy, so the units were the baseline.
    let saved = &record["commands"][RELATED];
    assert_eq!(saved["baseline"]["wholeCommand"], false, "{saved}");
    assert!(saved["reach"]["stoppedAt"].is_null(), "{saved}");
    assert_eq!(saved["reach"]["complete"], true, "{saved}");
    let mutants = result["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty());
    assert!(
        mutants.iter().all(|mutant| mutant["path"] == "switch"),
        "{result}"
    );
    assert!(mutants.iter().any(|mutant| mutant["outcome"] == "killed"));
}

#[test]
fn switch_verdict_vectors_pass() {
    let vectors = include_str!("../../../conformance/vectors/mutator/switch-verdict.jsonl");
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
