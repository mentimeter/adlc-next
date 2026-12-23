//! A run opened under an older step table, read by a binary with a newer one (contract 13).

use crate::support;

use adlc_conformance::fixture::Scratch;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use support::scratch_repo;

fn run(repo: &Path, args: &[&str]) -> (i32, Value) {
    let out = support::command()
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .args(args)
        .current_dir(repo)
        .output()
        .expect("cannot run adlc-next");
    let reply = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code().expect("exit code"), reply)
}

fn note(repo: &Path, run: &str, step: &str) {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let path = repo.join(format!(".adlc/changes/{run_folder}/{step}.md"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "Synthetic note\n").unwrap();
}

/// Starts a stubs run and passes `stub-one`. Returns the run id and its state folder.
fn passed_first_step(name: &str) -> (Scratch, String, PathBuf) {
    let repo = scratch_repo(name);
    let (code, started) = run(&repo, &["start", "Export rows"]);
    assert_eq!(code, 0, "{started}");
    let id = started["run"].as_str().unwrap().to_owned();
    note(&repo, &id, "stub-one");
    let (code, done) = run(&repo, &["done", "--step", "stub-one"]);
    assert_eq!(code, 0, "{done}");
    assert_eq!(done["step"], "stub-two");
    let dir = repo.join(".git/adlc-next/runs").join(&id);
    (repo, id, dir)
}

fn current_binds(dir: &Path) -> Value {
    let table: Value =
        serde_json::from_slice(&std::fs::read(dir.join("step-table.json")).unwrap()).unwrap();
    table["binds"].clone()
}

#[test]
fn run_continues_after_an_upgrade_that_adds_and_changes_later_steps() {
    let (repo, id, dir) = passed_first_step("upgrade-carries");
    let binds = current_binds(&dir);
    // The older binary had no `stub-three`, and its `stub-two` bound other evidence.
    let older = json!({
        "name": "stubs",
        "steps": ["stub-one", "stub-two"],
        "binds": {"stub-one": binds["stub-one"], "stub-two": "an older note file"},
    });
    std::fs::write(dir.join("step-table.json"), older.to_string()).unwrap();

    let (code, next) = run(&repo, &["next"]);
    assert_eq!(code, 0, "{next}");
    assert_eq!(next["step"], "stub-two");
    let table: Value =
        serde_json::from_slice(&std::fs::read(dir.join("step-table.json")).unwrap()).unwrap();
    assert_eq!(
        table["steps"],
        json!(["stub-one", "stub-two", "stub-three"])
    );
    assert_eq!(table["binds"], binds);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let carried: Vec<Value> = log
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["event"] == "step-table-carried")
        .collect();
    assert_eq!(carried.len(), 1, "{log}");
    assert_eq!(carried[0]["from"], older);

    for step in ["stub-two", "stub-three"] {
        note(&repo, &id, step);
        let (code, done) = run(&repo, &["done", "--step", step]);
        assert_eq!(code, 0, "{done}");
    }
    let (_, status) = run(&repo, &["status"]);
    assert_eq!(status["status"], "finished", "{status}");
}

/// Every ref in the repository and the commit that each names.
fn refs(repo: &Path) -> String {
    let out = adlc_conformance::test_env::git()
        .args(["show-ref", "--head"])
        .current_dir(repo)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn run_whose_passed_step_changed_meaning_goes_back_to_it() {
    // `next` and `status` show the reopened step at once. Another request moves the run and
    // tells the agent to call `next`.
    for (op, replied) in [("next", true), ("status", true), ("done", false)] {
        let (repo, id, dir) = passed_first_step(&format!("upgrade-goes-back-{op}"));
        let binds = current_binds(&dir);
        let older = json!({
            "name": "stubs",
            "steps": ["stub-one", "stub-two"],
            "binds": {"stub-one": "an older note file", "stub-two": binds["stub-two"]},
        });
        std::fs::write(dir.join("step-table.json"), older.to_string()).unwrap();
        let commits = refs(&repo);

        let (code, reply) = run(&repo, &[op]);
        if replied {
            assert_eq!(code, 0, "{op}: {reply}");
        } else {
            assert_eq!(code, 1, "{op}: {reply}");
            assert_eq!(reply["refusal"]["code"], "step-table-went-back", "{reply}");
            assert!(
                reply["refusal"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("went back to step `stub-one`"),
                "{reply}"
            );
        }
        // The run is bound to the new table, with `stub-one` open, and no owner question.
        let table: Value =
            serde_json::from_slice(&std::fs::read(dir.join("step-table.json")).unwrap()).unwrap();
        assert_eq!(table["binds"], binds, "{op}");
        let state: Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(state["open"], 0, "{op}: {state}");
        assert_eq!(state["waiting_for"], "agent", "{op}: {state}");
        assert_eq!(state["questions"], json!([]), "{op}: {state}");
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        let moves: Vec<Value> = log
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|line| line["event"] == "step-table-went-back")
            .collect();
        assert_eq!(moves.len(), 1, "{op}: {log}");
        assert_eq!(moves[0]["from"], older, "{op}");
        assert_eq!(moves[0]["step"], "stub-one", "{op}");
        // The run's commits stay.
        assert_eq!(refs(&repo), commits, "{op}");

        let (code, next) = run(&repo, &["next"]);
        assert_eq!(code, 0, "{op}: {next}");
        assert_eq!(next["step"], "stub-one", "{op}: {next}");
        for step in ["stub-one", "stub-two", "stub-three"] {
            note(&repo, &id, step);
            let (code, done) = run(&repo, &["done", "--step", step]);
            assert_eq!(code, 0, "{op}: {done}");
        }
        let (_, status) = run(&repo, &["status"]);
        assert_eq!(status["status"], "finished", "{op}: {status}");
    }
}
