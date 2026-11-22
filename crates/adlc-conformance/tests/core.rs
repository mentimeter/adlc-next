//! The conformance checks of the `adlc-next` binary. Each test returns early,
//! with a `skipped:` line, when `ADLC_NEXT_BIN` is unset. When it is set, the
//! tests run, and a binary that is missing or wrong fails them.

use adlc_conformance::core;
use adlc_conformance::fixture;
use adlc_conformance::vectors::{self, Case};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const QUICK: Duration = Duration::from_secs(60);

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
fn usage_vectors() {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use std::process::Stdio;

    for case in cases("evidence/statements.jsonl") {
        let Some(fixture) = case.value.get("usageFixture") else {
            continue;
        };
        assert_eq!(fixture["ref"], "present-empty");
        let scratch = fixture::Scratch::new(&scratch_base(), "usage-vector").unwrap();
        let git = |args: &[&str], input: &[u8]| {
            let mut child = core::isolated_command("git")
                .current_dir(&scratch.path)
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.test")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.test")
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(input).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "--quiet"], b"");
        let bytes = format!("{}\n", case.value["statements"][0].as_str().unwrap());
        let blob = git(&["hash-object", "-w", "--stdin"], bytes.as_bytes());
        let tree = git(
            &["mktree"],
            format!("100644 blob {blob}\tstatement.json\n").as_bytes(),
        );
        let commit = git(&["commit-tree", &tree, "-m", "fixture"], b"");
        let ticket = case.str("ticket");
        git(
            &["update-ref", &format!("refs/adlc/cert/{ticket}"), &commit],
            b"",
        );
        let shard = format!("{:x}", Sha256::digest(ticket.as_bytes()));
        let empty = git(&["mktree"], b"");
        let evidence_tree = git(
            &["mktree"],
            format!("040000 tree {empty}\tsha256\n").as_bytes(),
        );
        let evidence_commit = git(
            &["commit-tree", &evidence_tree, "-m", "fixture evidence"],
            b"",
        );
        git(
            &[
                "update-ref",
                &format!("refs/adlc/evidence/{}/{ticket}", &shard[..2]),
                &evidence_commit,
            ],
            b"",
        );
        let reference = format!("refs/adlc/evidence/{}/{ticket}", &shard[..2]);
        let root = git(&["ls-tree", &reference], b"");
        assert!(
            root.starts_with("040000 tree ")
                && root.ends_with("\tsha256")
                && root.lines().count() == 1,
            "{root}"
        );
        assert!(git(&["ls-tree", &format!("{reference}:sha256")], b"").is_empty());
        let Some(bin) = core::bin_or_skip("usage_vectors") else {
            return;
        };
        let mut input = input_of(&case, &["expect", "usageFixture"]);
        input["usageRepo"] = json!(scratch.path);
        let replies =
            core::run_jsonl(&bin, &["conformance", "statements"], None, &[input], QUICK).unwrap();
        assert_eq!(
            replies[0]["usageOutcome"],
            fixture["expect"],
            "{}: {}",
            case.at(),
            replies[0]
        );
    }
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
            if !cfg!(unix) && fixture::needs_symlinks(&case.value) {
                core::say(&format!(
                    "skipped: {} needs Unix symlinks (fixture.symlinks)",
                    case.id()
                ));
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
            if let Some(reason) = case.get("expect")["reasonContains"].as_str()
                && !reply["reason"]
                    .as_str()
                    .is_some_and(|text| text.contains(reason))
            {
                return Some(format!("reason should contain {reason:?}"));
            }
            if let Some(next) = case.get("expect")["nextContains"].as_str()
                && !reply["next"]
                    .as_str()
                    .is_some_and(|text| text.contains(next))
            {
                return Some(format!("next should contain {next:?}"));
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
    adlc_conformance::mutator::run_substitute_vectors(&bin);
}

#[test]
fn mutator_run_tests() {
    let Some(bin) = core::bin_or_skip("mutator_run_tests") else {
        return;
    };
    for pack in adlc_conformance::TEST_REPO_PACKS {
        adlc_conformance::mutator::run_test_repo_vectors(&bin, pack, "run-tests", &scratch_base());
    }
}

#[test]
fn mutator_test_repos() {
    let Some(bin) = core::bin_or_skip("mutator_test_repos") else {
        return;
    };
    for pack in adlc_conformance::TEST_REPO_PACKS {
        adlc_conformance::mutator::run_test_repo_vectors(&bin, pack, "mutate", &scratch_base());
    }
}

#[test]
fn adapter_serve() {
    let Some(bin) = core::bin_or_skip("adapter_serve") else {
        return;
    };
    core::run_serve_vectors(&bin, &scratch_base());
}

#[test]
fn adapter_phased_start() {
    let Some(bin) = core::bin_or_skip("adapter_phased_start") else {
        return;
    };
    core::run_serve_vector(&bin, &scratch_base(), "serve.reply-phases-opt-in");
}

#[test]
fn adapter_binary_missing() {
    adlc_conformance::shim::binary_missing(&scratch_base(), "open-run");
}

#[test]
fn adapter_binary_missing_no_run() {
    adlc_conformance::shim::binary_missing(&scratch_base(), "no-run");
}

#[test]
fn adapter_binary_missing_unreadable_run() {
    adlc_conformance::shim::binary_missing(&scratch_base(), "unreadable-run");
}

#[test]
fn adapter_binary_missing_no_repo() {
    adlc_conformance::shim::binary_missing(&std::env::temp_dir(), "no-repo");
}
