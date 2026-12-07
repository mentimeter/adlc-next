#![cfg(unix)]
//! The Rust pack's covering tests with the real toolchain (contract, "Mutation: covering
//! tests"). Without the coverage programs, the same run must show the note and run every
//! mutant as before. So each test holds on both kinds of machine.
use adlc_packs::mutation::mutate_reply;
use serde_json::{Value, json};
use std::{fs, path::Path};

const RELATED: &str = "cargo test -p base";

/// A workspace where `base` has three test targets and a documentation test:
///
/// | Code | Run by |
/// |---|---|
/// | `fee` | `tests/fees.rs`, which checks it |
/// | `idle` | `tests/slow.rs`, which sleeps and then checks it |
/// | `rate` | `tests/weak.rs`, which checks nothing, and a documentation test, which does |
/// | `unused` | no test |
fn workspace(name: &str) -> adlc_conformance::fixture::Scratch {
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
    fs::write(top.join("base/src/lib.rs"), SOURCE).unwrap();
    fs::write(
        top.join("base/tests/fees.rs"),
        "#[test]\nfn heavy() {\n    assert_eq!(base::fee(31), 9);\n    assert_eq!(base::fee(30), 4);\n}\n",
    )
    .unwrap();
    fs::write(
        top.join("base/tests/slow.rs"),
        "#[test]\nfn waits() {\n    std::thread::sleep(std::time::Duration::from_secs(3));\n    assert_eq!(base::idle(), 7);\n}\n",
    )
    .unwrap();
    fs::write(
        top.join("base/tests/weak.rs"),
        "#[test]\nfn calls() {\n    let _ = base::rate(3);\n}\n",
    )
    .unwrap();
    scratch
}

const SOURCE: &str = "pub fn fee(weight: u32) -> u32 {
    if weight > 30 {
        return 9;
    }
    4
}

pub fn idle() -> u32 {
    7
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
";
const FEE: std::ops::RangeInclusive<u64> = 1..=6;
const IDLE: std::ops::RangeInclusive<u64> = 8..=10;
const UNUSED: std::ops::RangeInclusive<u64> = 12..=17;
const RATE: std::ops::RangeInclusive<u64> = 19..=24;

/// One mutation run of every line of `base` takes minutes, and nextest runs each test in a
/// process of its own. So one test makes the run once and gives it to each check below.
#[test]
fn rust_coverage_run_of_the_workspace_decides_each_kind_of_mutant() {
    let scratch = workspace("coverage-cargo");
    let result = mutate_reply(
        &json!({"repo":scratch.path,"pack":"rust","testCommand":"cargo test","coverage":true,
        "changed":[{"file":"base/src/lib.rs","lines":null}]}),
    );
    assert!(result["mutants"].is_array(), "{result}");
    rust_mutant_runs_only_the_test_targets_that_cover_its_line(&result);
    rust_mutant_that_the_covering_tests_do_not_kill_runs_the_full_command(&result);
    rust_mutant_on_a_line_that_no_unit_covers_survives_only_after_the_full_command(&result);
}

/// True when the machine has the coverage programs and the run measured coverage. Without
/// them, the record must say what is missing and how to get it.
fn measured(result: &Value) -> bool {
    let record = &result["coverage"][RELATED];
    if record["status"] == "measured" {
        assert_eq!(record["complete"], true, "{result}");
        return true;
    }
    assert_eq!(record["status"], "unavailable", "{result}");
    let note = record["note"].as_str().unwrap();
    assert!(
        note.contains("not found") && note.contains("rustup component add llvm-tools"),
        "{result}"
    );
    false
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

fn rust_mutant_runs_only_the_test_targets_that_cover_its_line(result: &Value) {
    let covering = measured(result);
    // `fee` runs only in `tests/fees.rs`, and `idle` only in `tests/slow.rs`. The first
    // mutant that a test kills runs the full command, while the core proves that the test
    // passes alone without a mutant. Each later mutant never builds or runs another target.
    for (lines, command) in [
        (FEE, "cargo test -p base --test fees"),
        (IDLE, "cargo test -p base --test slow"),
    ] {
        let mutants = on_lines(result, lines);
        for mutant in &mutants {
            assert_eq!(mutant["outcome"], "killed", "{result}");
        }
        if !covering {
            continue;
        }
        let (first, later) = mutants.split_first().unwrap();
        assert_eq!(first["tests"], "related", "{result}");
        assert_eq!(first["command"], RELATED, "{result}");
        assert_eq!(first["subset"]["killed"], false, "{result}");
        assert_eq!(first["subset"]["command"], command, "{result}");
        assert!(!later.is_empty(), "{result}");
        for mutant in later {
            assert_eq!(mutant["tests"], "covering", "{result}");
            assert_eq!(mutant["command"], command, "{result}");
            assert_eq!(mutant["subset"]["killed"], true, "{result}");
            assert_eq!(mutant["subset"]["units"], 1, "{result}");
            assert_eq!(mutant["syntaxCheck"]["status"], "not-run", "{result}");
        }
    }
    // A covering kill of `fee` is over before `tests/slow.rs` could finish its 3 seconds.
    if covering {
        for mutant in &on_lines(result, FEE)[1..] {
            assert!(mutant["ms"].as_u64().unwrap() < 3_000, "{result}");
        }
    }
}

fn rust_mutant_that_the_covering_tests_do_not_kill_runs_the_full_command(result: &Value) {
    let covering = measured(result);
    // `tests/weak.rs` runs `rate` and checks nothing. Only the documentation test, which is
    // no unit, kills these mutants. The full related command decides the outcome.
    for mutant in on_lines(result, RATE) {
        assert_eq!(mutant["outcome"], "killed", "{result}");
        assert_eq!(mutant["tests"], "related", "{result}");
        assert_eq!(mutant["command"], RELATED, "{result}");
        if covering {
            assert_eq!(mutant["subset"]["killed"], false, "{result}");
            assert_eq!(
                mutant["subset"]["command"], "cargo test -p base --test weak",
                "{result}"
            );
        } else {
            assert!(mutant.get("subset").is_none(), "{result}");
        }
    }
}

fn rust_mutant_on_a_line_that_no_unit_covers_survives_only_after_the_full_command(result: &Value) {
    let covering = measured(result);
    for mutant in on_lines(result, UNUSED) {
        assert_eq!(mutant["outcome"], "survived", "{result}");
        assert_eq!(mutant["tests"], "related", "{result}");
        assert_eq!(mutant["command"], RELATED, "{result}");
        if covering {
            assert_eq!(
                mutant["subset"],
                json!({"units":0,"ms":0,"killed":false}),
                "{result}"
            );
        }
    }
}

#[test]
fn rust_run_with_few_mutants_measures_no_coverage() {
    let scratch = workspace("coverage-cargo-few");
    let result = mutate_reply(
        &json!({"repo":scratch.path,"pack":"rust","testCommand":"cargo test","coverage":true,
        "changed":[{"file":"base/src/lib.rs","lines":[9]}]}),
    );
    let mutants = on_lines(&result, IDLE);
    assert!(mutants.len() < 4, "{result}");
    assert_eq!(result["coverage"][RELATED]["status"], "skipped", "{result}");
    assert_eq!(
        result["coverage"][RELATED]["pending"],
        mutants.len(),
        "{result}"
    );
    for mutant in mutants {
        assert_eq!(mutant["outcome"], "killed", "{result}");
        assert_eq!(mutant["tests"], "related", "{result}");
        assert!(mutant.get("subset").is_none(), "{result}");
    }
}

/// A workspace where `tests/b_second.rs` passes only after `tests/a_first.rs` in the same
/// run: the first writes a marker for the process that started both, and the second needs
/// it. No test calls `unused`.
fn order_dependent_workspace(name: &str) -> adlc_conformance::fixture::Scratch {
    let scratch = workspace(name);
    let top = &scratch.path;
    for file in ["fees.rs", "slow.rs", "weak.rs"] {
        fs::remove_file(top.join("base/tests").join(file)).unwrap();
    }
    fs::write(
        top.join("base/src/lib.rs"),
        "pub fn unused(n: u32) -> u32 {\n    if n > 3 {\n        return 1;\n    }\n    2\n}\n",
    )
    .unwrap();
    // The marker is in the scratch folder, which the guard removes.
    let marker = format!(
        "std::path::Path::new({:?}).join(format!(\"marker-{{}}\", std::os::unix::process::parent_id()))",
        top.to_str().unwrap()
    );
    fs::write(
        top.join("base/tests/a_first.rs"),
        format!(
            "#[test]\nfn writes_marker() {{\n    std::fs::write({marker}, \"\").unwrap();\n}}\n"
        ),
    )
    .unwrap();
    fs::write(
        top.join("base/tests/b_second.rs"),
        format!("#[test]\nfn needs_marker() {{\n    let marker = {marker};\n    assert!(marker.exists());\n    std::fs::remove_file(marker).unwrap();\n}}\n"),
    )
    .unwrap();
    scratch
}

#[test]
fn rust_target_that_fails_alone_never_kills_a_mutant() {
    let outcomes = |coverage: bool| {
        let scratch = order_dependent_workspace(if coverage {
            "coverage-cargo-order"
        } else {
            "coverage-cargo-order-plain"
        });
        let result = mutate_reply(
            &json!({"repo":scratch.path,"pack":"rust","testCommand":"cargo test","coverage":coverage,
            "changed":[{"file":"base/src/lib.rs","lines":null}]}),
        );
        let mutants = result["mutants"]
            .as_array()
            .unwrap_or_else(|| panic!("{result}"));
        assert!(mutants.len() >= 4, "{result}");
        if coverage && result["coverage"][RELATED]["status"] == "measured" {
            // `tests/b_second.rs` fails alone, so the measurement chooses no tests.
            let units = result["coverage"][RELATED]["units"].as_array().unwrap();
            assert!(
                units
                    .iter()
                    .any(|u| u["select"] == json!(["--test", "b_second"]) && u["passed"] == false),
                "{result}"
            );
        }
        for mutant in mutants {
            assert_eq!(mutant["outcome"], "survived", "{result}");
            assert_eq!(mutant["tests"], "related", "{result}");
            assert_eq!(mutant["command"], RELATED, "{result}");
            assert!(mutant.get("subset").is_none(), "{result}");
        }
        mutants
            .iter()
            .map(|m| (m["id"].clone(), m["outcome"].clone()))
            .collect::<Vec<_>>()
    };
    // With coverage on, every mutant survives, exactly as without it.
    assert_eq!(outcomes(true), outcomes(false));
}
