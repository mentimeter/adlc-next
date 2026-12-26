//! The same checks run against an explicitly supplied binary and Cargo's binary.
use crate::{
    core,
    fixture::{self, Scratch},
    vectors::{self, Case},
};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
fn input_of(case: &Case, drop: &[&str]) -> Value {
    let mut object = case.value.as_object().cloned().unwrap_or_default();
    for key in ["section", "issue", "note"].iter().chain(drop) {
        object.remove(*key);
    }
    Value::Object(object)
}
pub fn run_substitute_vectors(bin: &Path) {
    let cases = vectors::load("mutator/substitute.jsonl").unwrap();
    let inputs = cases
        .iter()
        .map(|case| input_of(case, &["expect"]))
        .collect::<Vec<_>>();
    let replies = core::run_jsonl(
        bin,
        &["conformance", "substitute"],
        None,
        &inputs,
        Duration::from_secs(60),
    )
    .unwrap();
    for (case, reply) in cases.iter().zip(replies) {
        assert_eq!(reply["id"], case.value["id"]);
        assert_eq!(
            reply["mutants"],
            *case.get("expect"),
            "{}: {reply}",
            case.at()
        );
    }
}
pub fn run_test_repo_vectors(bin: &Path, pack: &str, op: &str, scratch: &Path) {
    let cases = vectors::load(&format!("mutator/{pack}-test-repo.jsonl"))
        .unwrap()
        .into_iter()
        .filter(|c| c.str("op") == op)
        .collect::<Vec<_>>();
    let uses = |prefix: &str| {
        cases
            .iter()
            .any(|case| case.str("testCommand").starts_with(prefix))
    };
    if (uses("node ") && !needs_node("mutator vectors"))
        || (uses("ruby ") && !needs_ruby("mutator vectors"))
        || (uses("python3 ") && !needs_pytest("mutator vectors"))
    {
        return;
    }
    if op == "mutate" {
        let manifest = vectors::repo_root()
            .join("packs")
            .join(pack)
            .join("pack.json");
        let manifest: Value = serde_json::from_slice(
            &std::fs::read(&manifest)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", manifest.display())),
        )
        .unwrap_or_else(|e| panic!("cannot parse the {pack} pack manifest: {e}"));
        let ci = std::env::var_os("CI").is_some();
        let mut repos = cases
            .iter()
            .map(|case| case.str("repo"))
            .collect::<Vec<_>>();
        repos.sort_unstable();
        repos.dedup();
        for repo in repos {
            let missing = missing_fixture_tools(&manifest, &vectors::repo_root().join(repo));
            if let Some(note) = missing_tools_skip("mutator vectors", repo, &missing, ci) {
                core::say(&format!("skipped: {note}"));
                return;
            }
        }
    }
    let start = adlc_base::clock::now();
    std::thread::scope(|scope| {
        // Each worker owns one fixture copy. The two whole-file cases run together.
        let workers = cases
            .iter()
            .map(|case| {
                scope.spawn(move || {
                    let scratch = Scratch::new(scratch, op).expect("cannot make a scratch folder");
                    let repo = scratch.path.join("repo");
                    fixture::copy_tree(&vectors::repo_root().join(case.str("repo")), &repo)
                        .expect("cannot copy the test repository");
                    let mut input = input_of(case, &["expect", "op"]);
                    input["repo"] = json!(repo.to_string_lossy());
                    if op == "mutate" {
                        input["pack"] = json!(pack);
                    }
                    let replies = core::run_jsonl(
                        bin,
                        &["conformance", op],
                        None,
                        &[input],
                        Duration::from_secs(900),
                    )
                    .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
                    let reply = &replies[0];
                    assert_eq!(reply["id"], case.value["id"]);
                    if op == "run-tests" {
                        assert_eq!(
                            reply["passed"],
                            case.get("expect")["passed"],
                            "{}: {reply}",
                            case.at()
                        );
                    } else {
                        if let Some(problem) = check_mutation(case, reply) {
                            panic!("{}: {problem}. Reply: {reply}", case.at());
                        }
                        let mutants = reply["mutants"].as_array().unwrap();
                        let count = |outcome: &str| {
                            mutants.iter().filter(|m| m["outcome"] == outcome).count()
                        };
                        eprintln!(
                            "{}: total={}, invalid={}, unviable={}, survived={}, killed={}, timeout={}",
                            case.id(),
                            mutants.len(),
                            count("invalid"),
                            count("unviable"),
                            count("survived"),
                            count("killed"),
                            count("timeout")
                        );
                    }
                })
            })
            .collect::<Vec<_>>();
        for worker in workers {
            worker.join().unwrap();
        }
    });
    eprintln!("{op} vectors elapsed: {:?}", adlc_base::clock::since(start));
}
pub fn needs_node(name: &str) -> bool {
    needs_program(
        std::process::Command::new("node"),
        "node",
        "Install Node 24.",
        name,
    )
}
/// Whether `python3 -m pytest` runs. When it does not, the test skips locally and fails in CI.
pub fn needs_pytest(name: &str) -> bool {
    let mut command = std::process::Command::new("python3");
    command.args(["-m", "pytest"]);
    needs_program(
        command,
        "python3 -m pytest",
        "Install Python 3 with pytest, for example with `bash scripts/python-tools.sh <folder>`, and put its bin folder first on PATH.",
        name,
    )
}
pub fn needs_ruby(name: &str) -> bool {
    needs_program(
        std::process::Command::new("ruby"),
        "ruby",
        "Install Ruby 3.2 or newer.",
        name,
    )
}
/// Whether `program --version` runs. When it does not, the test skips locally and fails in CI.
fn needs_program(mut command: std::process::Command, program: &str, fix: &str, name: &str) -> bool {
    if command
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return true;
    }
    crate::test_env::skip(name, &format!("the program `{program}`"), fix);
    false
}
/// The `setup.tools` of a pack manifest that are missing from the fixture repository.
pub fn missing_fixture_tools(pack: &Value, fixture: &Path) -> Vec<String> {
    pack["setup"]["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|tool| !fixture.join(tool).is_file())
        .map(str::to_string)
        .collect()
}
/// The skip note when tools are missing, or `None` when the vectors can run.
/// In CI a missing tool fails instead. The caller prints the note.
fn missing_tools_skip(name: &str, repo: &str, missing: &[String], ci: bool) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    let message = format!(
        "{} is missing in {repo}. Install the fixture dependencies there, as conformance/README.md says. ({name})",
        missing.join(", ")
    );
    assert!(!ci, "{message}");
    Some(message)
}
/// Every mutant that ran records its syntaxCheck outcome. A survivor never ran the check. An
/// unviable mutant failed it with a reason, or passed it when the tests reported a load
/// failure, such as pytest's collection errors. A killed mutant either skipped it or passed it.
fn check_syntax_check(mutants: &[Value]) -> Option<String> {
    for m in mutants {
        let id = m["id"].as_str().unwrap_or("?");
        let check = &m["syntaxCheck"];
        let status = check["status"].as_str();
        let reason = check["reason"].as_str().unwrap_or("");
        let bad = match m["outcome"].as_str() {
            Some("invalid") => !check.is_null(),
            Some("survived") => status != Some("not-run") || !reason.is_empty(),
            Some("unviable") => match status {
                Some("fail") => reason.is_empty(),
                Some("pass") => !reason.is_empty(),
                _ => true,
            },
            Some("killed") => !matches!(status, Some("not-run" | "pass")) || !reason.is_empty(),
            _ => true,
        };
        if bad {
            return Some(format!(
                "mutant {id} records syntaxCheck {check} for outcome {}",
                m["outcome"]
            ));
        }
    }
    None
}
fn check_mutation(case: &Case, reply: &Value) -> Option<String> {
    let Some(mutants) = reply["mutants"].as_array() else {
        return Some("the reply needs a mutants list".into());
    };
    let outcome = |m: &Value| m["outcome"].as_str().unwrap_or("").to_string();
    let survivors = mutants.iter().filter(|m| outcome(m) == "survived").count();
    let invalid = mutants.iter().filter(|m| outcome(m) == "invalid").count();
    let total = mutants.len();
    if mutants.iter().any(|m| {
        !matches!(
            m["outcome"].as_str(),
            Some("killed" | "survived" | "invalid" | "unviable")
        )
    }) {
        return Some("every mutant must finish without a timeout".into());
    }
    let expect = case.get("expect");
    let count = |key: &str| expect[key].as_u64().map(|n| n as usize);
    let unviable = mutants.iter().filter(|m| outcome(m) == "unviable").count();
    if let Some(min) = count("unviableMin")
        && unviable < min
    {
        return Some(format!(
            "{unviable} unviable mutants; at least {min} expected"
        ));
    }
    let killed = mutants.iter().filter(|m| outcome(m) == "killed").count();
    if let Some(min) = count("killedMin")
        && killed < min
    {
        return Some(format!("{killed} killed mutants; at least {min} expected"));
    }
    if let Some(max) = count("killedMax")
        && killed > max
    {
        return Some(format!("{killed} killed mutants; at most {max} expected"));
    }
    if expect["syntaxCheckRecorded"] == Value::Bool(true)
        && let Some(message) = check_syntax_check(mutants)
    {
        return Some(message);
    }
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
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fixture_tools_lists_only_absent_tools() {
        let scratch = Scratch::temp("fixture-tools");
        std::fs::create_dir_all(scratch.path.join("a")).unwrap();
        std::fs::write(scratch.path.join("a/tool"), "").unwrap();
        let pack = json!({"setup": {"tools": ["a/tool", "b/tool"]}});
        assert_eq!(missing_fixture_tools(&pack, &scratch.path), ["b/tool"]);
        assert!(missing_fixture_tools(&json!({}), &scratch.path).is_empty());
    }

    #[test]
    fn missing_fixture_tools_skip_outside_ci() {
        let note = missing_tools_skip("test", "repo", &["x".into()], false).unwrap();
        assert!(note.starts_with("x is missing in repo."), "{note}");
    }

    #[test]
    #[should_panic(expected = "is missing in")]
    fn missing_fixture_tools_fail_in_ci() {
        missing_tools_skip("test", "repo", &["x".into()], true);
    }

    #[test]
    fn present_fixture_tools_run_everywhere() {
        assert_eq!(missing_tools_skip("test", "repo", &[], true), None);
        assert_eq!(missing_tools_skip("test", "repo", &[], false), None);
    }
}
