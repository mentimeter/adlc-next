//! The conformance checks of the `adlc-next` binary. Each test returns early,
//! with a `skipped:` line, when `ADLC_NEXT_BIN` is unset. When it is set, the
//! tests run, and a binary that is missing or wrong fails them.

use adlc_conformance::core;
use adlc_conformance::fixture::{self, Scratch};
use adlc_conformance::vectors::{self, Case};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const QUICK: Duration = Duration::from_secs(60);
const MUTATION: Duration = Duration::from_secs(900);

#[test]
fn statements_vectors() {
    let Some(bin) = core::bin_or_skip("statements_vectors") else {
        return;
    };
    run_area(
        &bin,
        "statements",
        "evidence/statements.jsonl",
        &["expect"],
        |case, reply| {
            (reply["outcome"] != case.value["expect"]).then(|| "statement outcome differs".into())
        },
    );
}

#[test]
fn scrub_vectors() {
    let Some(bin) = core::bin_or_skip("scrub_vectors") else {
        return;
    };
    let cases = cases("evidence/scrub.jsonl");
    let join = |parts: &Value| {
        parts
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap())
            .collect::<String>()
    };
    let inputs: Vec<_> = cases
        .iter()
        .map(|case| {
            let known: Vec<String> = case.value["known"]
                .as_array()
                .into_iter()
                .flatten()
                .map(join)
                .collect();
            json!({"id":case.id(), "text":join(&case.value["input"]), "known":known})
        })
        .collect();
    let replies = core::run_jsonl(&bin, &["conformance", "scrub"], None, &inputs, QUICK).unwrap();
    report(&cases, &replies, |case, reply| {
        let expected = join(&case.value["output"]);
        (reply["text"] != expected || reply["again"] != expected)
            .then(|| "scrubbed text or repeat differs".into())
    });
}

#[test]
fn signals_rules_and_steps() {
    let Some(bin) = core::bin_or_skip("signals_rules_and_steps") else {
        return;
    };
    for file in [
        "signals/rules.jsonl",
        "signals/steps.jsonl",
        "signals/why.jsonl",
    ] {
        run_area(&bin, "signals", file, &["expect"], |case, reply| {
            for (key, want) in case.get("expect").as_object().unwrap() {
                if key == "reasonHas" {
                    for (id, needle) in want.as_object().unwrap() {
                        let reason = reply["signals"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|s| s["id"] == *id)
                            .and_then(|s| s["reason"].as_str())
                            .unwrap_or("");
                        if !reason.contains(needle.as_str().unwrap()) {
                            return Some(format!("{id} reason must contain {needle}"));
                        }
                    }
                } else if key == "signals" {
                    let actual: Vec<_> = reply["signals"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|s| json!({"id":s["id"],"from":s["from"]}))
                        .collect();
                    if json!(actual) != *want {
                        return Some(format!("signals should be {want}"));
                    }
                } else if reply[key] != *want {
                    return Some(format!("{key} should be {want}"));
                }
            }
            None
        });
    }
}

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
fn signing_identity() {
    let Some(bin) = core::bin_or_skip("signing_identity") else {
        return;
    };
    run_area(
        &bin,
        "signing",
        "signing/identity.jsonl",
        &["expect"],
        |case, reply| {
            (reply["outcome"] != case.value["expect"]).then(|| "identity outcome differs".into())
        },
    );
}

#[test]
fn signing_local_signature() {
    let Some(bin) = core::bin_or_skip("signing_local_signature") else {
        return;
    };
    run_area(
        &bin,
        "local-signature",
        "signing/local-signature.jsonl",
        &["expect"],
        |case, reply| {
            (reply["outcome"] != case.value["expect"]).then(|| "signature shape differs".into())
        },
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

#[test]
fn adapter_serve() {
    let Some(bin) = core::bin_or_skip("adapter_serve") else {
        return;
    };
    core::run_serve_vectors(&bin, &scratch_base());
}

#[test]
fn adapter_binary_missing() {
    let scratch = Scratch::new(&scratch_base(), "binary-missing").unwrap();
    adlc_conformance::shim::binary_missing(&scratch.path);
}
