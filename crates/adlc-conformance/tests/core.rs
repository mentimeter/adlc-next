//! The conformance checks of the `adlc-next` binary. Each test returns early,
//! with a `skipped:` line, when `ADLC_NEXT_BIN` is unset. When it is set, the
//! tests run, and a binary that is missing or wrong fails them.

use adlc_conformance::core::{self, Serve};
use adlc_conformance::fixture::{self, Scratch};
use adlc_conformance::vectors::{self, Case};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const QUICK: Duration = Duration::from_secs(60);
const MUTATION: Duration = Duration::from_secs(900);
const REPLY: Duration = Duration::from_secs(10);

fn scratch_base() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
}

fn cases(file: &str) -> Vec<Case> {
    vectors::load(file).unwrap_or_else(|e| panic!("{e}"))
}

/// The vector's fields minus the ones that only describe it.
fn input_of(case: &Case, drop: &[&str]) -> Value {
    let mut object: Map<String, Value> = case.value.as_object().cloned().unwrap_or_default();
    for key in ["section", "issue", "note"].iter().chain(drop) {
        object.remove(*key);
    }
    Value::Object(object)
}

/// Sends every case of `file` to `adlc-next conformance <area>` and checks
/// each reply with `check`, which returns a problem or nothing.
fn run_area(
    bin: &Path,
    area: &str,
    file: &str,
    drop: &[&str],
    check: impl Fn(&Case, &Value) -> Option<String>,
) {
    let cases: Vec<_> = cases(file)
        .into_iter()
        .filter(|case| {
            if !cfg!(unix) && case.value.get("fixture").is_some() {
                core::say(&format!("skipped: {} needs Unix symlinks", case.id()));
                false
            } else {
                true
            }
        })
        .collect();
    let mut fixtures = Vec::new();
    let inputs: Vec<Value> = cases
        .iter()
        .map(|case| {
            let mut input = input_of(case, drop);
            fixtures.push(
                fixture::materialise_paths(&scratch_base(), &mut input)
                    .unwrap_or_else(|e| panic!("{}: {e}", case.at())),
            );
            input
        })
        .collect();
    let replies = core::run_jsonl(bin, &["conformance", area], None, &inputs, QUICK)
        .unwrap_or_else(|e| panic!("{e}"));
    report(&cases, &replies, check);
}

fn report(cases: &[Case], replies: &[Value], check: impl Fn(&Case, &Value) -> Option<String>) {
    let mut errors = Vec::new();
    for (case, reply) in cases.iter().zip(replies) {
        if reply["id"].as_str() != Some(case.id()) {
            errors.push(format!(
                "{}: the reply's id is {}, not the vector's id",
                case.at(),
                reply["id"]
            ));
        } else if let Some(problem) = check(case, reply) {
            errors.push(format!("{}: {problem}. Reply: {reply}", case.at()));
        }
    }
    assert!(
        errors.is_empty(),
        "{} of {} vectors failed:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
}

#[test]
fn path_rules_glob() {
    let Some(bin) = core::bin_or_skip("path_rules_glob") else {
        return;
    };
    run_area(
        &bin,
        "glob",
        "path-rules/glob.jsonl",
        &["match"],
        |case, reply| {
            let want = case.get("match");
            (reply["match"] != *want).then(|| format!("match should be {want}"))
        },
    );
}

#[test]
fn path_rules_tool_before() {
    let Some(bin) = core::bin_or_skip("path_rules_tool_before") else {
        return;
    };
    run_area(
        &bin,
        "tool-before",
        "path-rules/tool-before.jsonl",
        &["expect"],
        |case, reply| {
            let want = case.get("expect")["decision"].as_str().unwrap_or("");
            if reply["decision"].as_str() != Some(want) {
                return Some(format!("decision should be {want:?}"));
            }
            // Contract 7.2 and 8: a denial names a reason and the next action.
            if want == "deny"
                && !(core::non_empty_str(&reply["reason"]) && core::non_empty_str(&reply["next"]))
            {
                return Some("a denial needs a non-empty reason and next".into());
            }
            None
        },
    );
}

#[test]
fn mutator_substitute() {
    let Some(bin) = core::bin_or_skip("mutator_substitute") else {
        return;
    };
    run_area(
        &bin,
        "substitute",
        "mutator/substitute.jsonl",
        &["expect"],
        |case, reply| {
            let want = case.get("expect");
            (reply["mutants"] != *want).then(|| format!("mutants should be {want}, in this order"))
        },
    );
}

/// Each case gets its own copy of the test repository, so a binary that
/// leaves a mutant behind cannot spoil the next case.
fn run_test_repo_cases(bin: &Path, op: &str, check: impl Fn(&Case, &Value) -> Option<String>) {
    let cases: Vec<Case> = cases("mutator/rust-test-repo.jsonl")
        .into_iter()
        .filter(|c| c.str("op") == op)
        .collect();
    let mut replies = Vec::new();
    for case in &cases {
        let scratch = Scratch::new(&scratch_base(), op).expect("cannot make a scratch folder");
        let repo = scratch.path.join("repo");
        fixture::copy_tree(&vectors::repo_root().join(case.str("repo")), &repo)
            .expect("cannot copy the test repository");
        let mut input = input_of(case, &["expect", "op"]);
        input["repo"] = json!(repo.to_string_lossy());
        if op == "mutate" {
            input["pack"] = json!("rust");
        }
        let reply = core::run_jsonl(bin, &["conformance", op], None, &[input], MUTATION)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        replies.extend(reply);
    }
    report(&cases, &replies, check);
}

#[test]
fn mutator_run_tests() {
    let Some(bin) = core::bin_or_skip("mutator_run_tests") else {
        return;
    };
    run_test_repo_cases(&bin, "run-tests", |case, reply| {
        let want = &case.get("expect")["passed"];
        (reply["passed"] != *want).then(|| format!("passed should be {want}"))
    });
}

#[test]
fn mutator_rust_test_repo() {
    let Some(bin) = core::bin_or_skip("mutator_rust_test_repo") else {
        return;
    };
    run_test_repo_cases(&bin, "mutate", check_mutation);
}

fn check_mutation(case: &Case, reply: &Value) -> Option<String> {
    let Some(mutants) = reply["mutants"].as_array() else {
        return Some("the reply needs a mutants list".into());
    };
    let outcome = |m: &Value| m["outcome"].as_str().unwrap_or("").to_string();
    let survivors = mutants.iter().filter(|m| outcome(m) == "survived").count();
    let invalid = mutants.iter().filter(|m| outcome(m) == "invalid").count();
    let total = mutants.len();
    let expect = case.get("expect");
    let count = |key: &str| expect[key].as_u64().map(|n| n as usize);
    if let Some(min) = count("mutantsMin")
        && total < min
    {
        return Some(format!("{total} mutants; at least {min} expected"));
    }
    if let Some(max) = count("mutantsMax")
        && total > max
    {
        return Some(format!("{total} mutants; at most {max} expected"));
    }
    if let Some(min) = count("survivorsMin")
        && survivors < min
    {
        return Some(format!("{survivors} survivors; at least {min} expected"));
    }
    if let Some(max) = count("survivorsMax")
        && survivors > max
    {
        return Some(format!("{survivors} survivors; at most {max} expected"));
    }
    if let Some(limit) = count("invalidBelowPercent")
        && total > 0
        && invalid * 100 >= limit * total
    {
        return Some(format!(
            "{invalid} of {total} mutants are invalid; fewer than {limit}% expected"
        ));
    }
    if expect["linesWithinChanged"] == Value::Bool(true) {
        let changed = case.get("changed").as_array().cloned().unwrap_or_default();
        for m in mutants {
            let inside = changed.iter().any(|c| {
                c["file"] == m["file"]
                    && (c["lines"].is_null()
                        || c["lines"]
                            .as_array()
                            .is_some_and(|l| l.contains(&m["line"])))
            });
            if !inside {
                return Some(format!("mutant {m} is outside the changed lines"));
            }
        }
    }
    None
}

fn git_init(dir: &Path) {
    let status = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(dir)
        .status()
        .expect("git is needed for the serve checks");
    assert!(status.success(), "git init failed in {}", dir.display());
}

#[test]
fn adapter_serve() {
    let Some(bin) = core::bin_or_skip("adapter_serve") else {
        return;
    };
    let mut errors = Vec::new();
    let cases = cases("adapter/serve.jsonl");
    for case in &cases {
        // A fresh repository with no run in it, and a fresh process.
        let scratch = Scratch::new(&scratch_base(), "serve").expect("cannot make a scratch folder");
        git_init(&scratch.path);
        let mut serve = Serve::start(&bin, &scratch.path).unwrap_or_else(|e| panic!("{e}"));
        for (index, step) in case
            .get("exchange")
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let line = match (step.get("send"), step.get("raw")) {
                (Some(send), _) => send.to_string(),
                (None, Some(raw)) => raw.as_str().unwrap_or("").to_string(),
                (None, None) => unreachable!("checked by the schema"),
            };
            let reply = match serve.ask(&line, REPLY) {
                Ok(reply) => reply,
                Err(e) => {
                    errors.push(format!("{} step {index}: {e}", case.at()));
                    break;
                }
            };
            if let Some(problem) = check_serve_reply(step, &reply) {
                errors.push(format!(
                    "{} step {index}: {problem}. Reply: {reply}",
                    case.at()
                ));
            }
        }
    }
    assert!(
        errors.is_empty(),
        "{} problems in {} vectors:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
}

fn check_serve_reply(step: &Value, reply: &Value) -> Option<String> {
    let expect = &step["expect"];
    if expect["idNull"] == Value::Bool(true) {
        if !reply["id"].is_null() {
            return Some("the reply's id should be null".into());
        }
    } else if reply["id"] != step["send"]["id"] {
        return Some(format!("the reply's id should be {}", step["send"]["id"]));
    }
    if reply["ok"] != expect["ok"] {
        return Some(format!("ok should be {}", expect["ok"]));
    }
    if let Some(decision) = expect["decision"].as_str()
        && reply["decision"].as_str() != Some(decision)
    {
        return Some(format!("decision should be {decision:?}"));
    }
    if expect.get("nudge").is_some() && !reply["nudge"].is_null() {
        return Some("there should be no nudge".into());
    }
    if expect["textNonEmpty"] == Value::Bool(true) && !core::non_empty_str(&reply["text"]) {
        return Some("text should be a non-empty string".into());
    }
    if expect["refusal"] == Value::Bool(true) && !core::is_refusal(reply) {
        return Some(
            "a refusal needs ok false and a non-empty refusal.code, .message and .next".into(),
        );
    }
    None
}

#[test]
fn adapter_binary_missing() {
    // These vectors check the shim, with no binary at all. The shim and its
    // conformance script come with issue #13; the schema test checks the file now.
    core::say(
        "skipped: adapter/binary-missing.jsonl runs in the shim's conformance script (#13), not here.",
    );
}
