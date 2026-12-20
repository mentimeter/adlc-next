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
/// | `idle` | `tests/a_slow.rs`, which marks that it ran and then checks it |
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
    fs::create_dir_all(top.join("target")).unwrap();
    fs::write(
        top.join("base/tests/fees.rs"),
        "#[test]\nfn heavy() {\n    assert_eq!(base::fee(31), 9);\n    assert_eq!(base::fee(30), 4);\n}\n",
    )
    .unwrap();
    fs::write(top.join("base/tests/a_slow.rs"), slow_test(&marker(top))).unwrap();
    fs::write(
        top.join("base/tests/weak.rs"),
        "#[test]\nfn calls() {\n    let _ = base::rate(3);\n}\n",
    )
    .unwrap();
    scratch
}

/// The marker file of `tests/a_slow.rs`. It is in the build folder, which no run copies.
fn marker(top: &Path) -> std::path::PathBuf {
    top.join("target/slow-ran")
}

/// `waits` stands for a slow test. Each run of it adds one line to `marker`: the source of
/// `base` that its program was built from, quoted. So the marker names each mutant that
/// `tests/a_slow.rs` ran with. One write makes the line, so lines of two runs do not mix.
/// `cargo test` runs test targets in the order of their names and stops after the first that
/// fails. So the name starts with `a`: a full command runs it before `tests/fees.rs` can fail.
fn slow_test(marker: &Path) -> String {
    format!(
        "#[test]
fn waits() {{
    use std::io::Write;
    let line = format!(\"{{:?}}\\n\", include_str!(\"../src/lib.rs\"));
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open({marker:?})
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();
    assert_eq!(base::idle(), 7);
}}
"
    )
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
    rust_mutant_runs_only_the_test_targets_that_cover_its_line(&result, &marker(&scratch.path));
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

/// The source of `base` with `mutant` written in, quoted as a line of the marker.
fn mutated(mutant: &Value) -> String {
    let line = usize::try_from(mutant["line"].as_u64().unwrap()).unwrap();
    let column = usize::try_from(mutant["column"].as_u64().unwrap()).unwrap();
    // The source is ASCII, so a column counts bytes.
    let start = SOURCE
        .split_inclusive('\n')
        .take(line - 1)
        .map(str::len)
        .sum::<usize>()
        + column
        - 1;
    let original = mutant["original"].as_str().unwrap();
    assert!(SOURCE[start..].starts_with(original), "{mutant}");
    let text = format!(
        "{}{}{}",
        &SOURCE[..start],
        mutant["replacement"].as_str().unwrap(),
        &SOURCE[start + original.len()..]
    );
    format!("{text:?}")
}

fn rust_mutant_runs_only_the_test_targets_that_cover_its_line(result: &Value, marker: &Path) {
    let covering = measured(result);
    // `fee` runs only in `tests/fees.rs`, and `idle` only in `tests/a_slow.rs`. The first
    // mutant that a test kills runs the full command, while the core proves that the test
    // passes alone without a mutant. Each later mutant never builds or runs another target.
    for (lines, command) in [
        (FEE, "cargo test -p base --test fees"),
        (IDLE, "cargo test -p base --test a_slow"),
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
    // A covering kill of `fee` never ran `tests/a_slow.rs`: no line of its marker holds the
    // mutant. The first mutant of `fee` ran the full command, which runs `tests/a_slow.rs`
    // before `tests/fees.rs` fails, and each mutant of `idle` ran it. So the marker names
    // each of them.
    if covering {
        let marked = fs::read_to_string(marker).unwrap();
        let ran = marked.lines().collect::<Vec<_>>();
        let fee = on_lines(result, FEE);
        for mutant in on_lines(result, IDLE).into_iter().chain([fee[0]]) {
            assert!(
                ran.contains(&mutated(mutant).as_str()),
                "{mutant}\n{marked}"
            );
        }
        for mutant in &fee[1..] {
            assert!(
                !ran.contains(&mutated(mutant).as_str()),
                "{mutant}\n{marked}"
            );
        }
        // Every line is the plain source or the source of a mutant whose command runs
        // `tests/a_slow.rs`. So a source rebuilt wrongly above cannot make the check of the
        // later `fee` mutants pass without cause, and no mutant ran the slow test under a
        // command that does not name it.
        let expected = result["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|mutant| {
                let command = mutant["command"].as_str().unwrap_or_default();
                command == RELATED || command.ends_with("--test a_slow")
            })
            .map(mutated)
            .chain([format!("{SOURCE:?}")])
            .collect::<Vec<_>>();
        for line in &ran {
            assert!(
                expected.iter().any(|source| source == line),
                "{line}\n{marked}"
            );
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
