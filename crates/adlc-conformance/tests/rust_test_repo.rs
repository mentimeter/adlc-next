//! Checks of the Rust pack's test repository itself, with no binary: each
//! test file does what its vectors say, and the strong test kills the listed
//! mutants that the hollow test lets through. Without these, a vector about
//! the mutator could pass against a fixture that proves nothing.
//!
//! These build the test repository with cargo, so they take some seconds.

use adlc_conformance::fixture::{self, Scratch};
use adlc_conformance::vectors::{self, Case};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const TEST_REPO: &str = "conformance/packs/rust/test-repo";

fn scratch_base() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
}

fn copy_of_test_repo(label: &str) -> Scratch {
    let scratch = Scratch::new(&scratch_base(), label).expect("cannot make a scratch folder");
    fixture::copy_tree(
        &vectors::repo_root().join(TEST_REPO),
        &scratch.path.join("repo"),
    )
    .expect("cannot copy the test repository");
    scratch
}

fn cases(file: &str) -> Vec<Case> {
    vectors::load(file).unwrap_or_else(|e| panic!("{e}"))
}

fn run(command: &str, repo: &Path, target: &Path) -> fixture::Outcome {
    fixture::run_test_command(command, repo, target).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn run_tests_vectors_hold_on_the_test_repo() {
    let scratch = copy_of_test_repo("run-tests");
    let repo = scratch.path.join("repo");
    let target = scratch.path.join("target");
    let mut errors = Vec::new();
    for case in cases("mutator/rust-test-repo.jsonl") {
        if case.str("op") != "run-tests" {
            continue;
        }
        let want = case.get("expect")["passed"].as_bool().expect("schema");
        let outcome = run(case.str("testCommand"), &repo, &target);
        if outcome.passed != want {
            errors.push(format!(
                "{}: `{}` passed = {}, the vector says {want}. Output:\n{}",
                case.at(),
                case.str("testCommand"),
                outcome.passed,
                outcome.output
            ));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn listed_mutants_have_their_outcomes() {
    let scratch = copy_of_test_repo("mutants");
    let repo = scratch.path.join("repo");
    let target = scratch.path.join("target");
    let mutants = cases("mutator/rust-fixture-mutants.jsonl");
    let mut errors = Vec::new();
    let mut hollow_survivors = 0;
    let mut last = None;
    for case in &mutants {
        let path = repo.join(case.str("file"));
        let original = fs::read_to_string(&path).expect("read the file to mutate");
        let line = case.get("line").as_u64().unwrap_or(0) as usize;
        let mutated = fixture::replace_on_line(&original, line, case.str("from"), case.str("to"))
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let now = SystemTime::now();
        fs::write(&path, &mutated).expect("write the mutant");
        // Stamp after the current clock, not a fixed schedule, so the stamp is
        // newer than the last build however slow it was. The 2 s margin covers
        // coarse file-system time stamps.
        let stamp = fixture::mutant_time(last, now);
        last = Some(stamp);
        fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(stamp))
            .expect("set the mutant's time stamp");
        for which in ["hollow", "strong"] {
            let want = case.str(which);
            let outcome = run(
                &format!("cargo test --offline --test {which}"),
                &repo,
                &target,
            );
            let got = if outcome.passed { "survives" } else { "killed" };
            if which == "hollow" && outcome.passed {
                hollow_survivors += 1;
            }
            if got != want {
                errors.push(format!(
                    "{}: the {which} test {got} this mutant; the vector says {want}",
                    case.at()
                ));
            }
        }
        fs::write(&path, &original).expect("restore the file");
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    assert!(
        hollow_survivors > 0,
        "the hollow test killed every listed mutant, so it is not hollow"
    );
}
