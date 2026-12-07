//! Each save records the core build in `state.json`, and an older core refuses
//! a run that a newer core saved (contract 13, "The run's writer").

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
    let path = repo.join(format!(".adlc/changes/{run}/{step}.md"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "Synthetic note\n").unwrap();
}

/// Starts a stubs run. Returns the repository, the run id and its state folder.
fn started(name: &str) -> (Scratch, String, PathBuf) {
    let repo = scratch_repo(name);
    let (code, started) = run(&repo, &["start", "Export rows"]);
    assert_eq!(code, 0, "{started}");
    let id = started["run"].as_str().unwrap().to_owned();
    let dir = repo.join(".git/adlc-next/runs").join(&id);
    (repo, id, dir)
}

fn state(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap()
}

fn set_writer(dir: &Path, writer: Value) {
    let mut value = state(dir);
    value["writer"] = writer;
    std::fs::write(dir.join("state.json"), value.to_string()).unwrap();
}

#[test]
fn each_save_records_the_core_version_and_build_contract() {
    let (repo, id, dir) = started("writer-recorded");
    let version = env!("CARGO_PKG_VERSION");
    let writer = &state(&dir)["writer"];
    assert_eq!(writer["version"], version, "{writer}");
    let build = writer["build"].as_str().unwrap();
    assert!(
        build.starts_with(&format!("{version}+commit."))
            || build.starts_with(&format!("{version}+binary.")),
        "{build}"
    );

    // An older writer is replaced by this core at the next save.
    set_writer(&dir, json!({"version": "0.0.1", "build": "0.0.1+commit.0"}));
    note(&repo, &id, "stub-one");
    let (code, done) = run(&repo, &["done", "--step", "stub-one"]);
    assert_eq!(code, 0, "{done}");
    assert_eq!(state(&dir)["writer"]["build"], build);
}

#[test]
fn a_core_older_than_the_run_writer_refuses_contract() {
    let (repo, _, dir) = started("writer-newer");
    set_writer(
        &dir,
        json!({"version": "999.0.0", "build": "999.0.0+commit.0123abc"}),
    );
    let before = std::fs::read(dir.join("state.json")).unwrap();
    let table = std::fs::read(dir.join("step-table.json")).unwrap();
    for op in [&["next"][..], &["status"], &["done", "--step", "stub-one"]] {
        let (code, reply) = run(&repo, op);
        assert_eq!(code, 1, "{reply}");
        assert_eq!(reply["refusal"]["code"], "core-too-old", "{reply}");
        let message = reply["refusal"]["message"].as_str().unwrap();
        assert!(message.contains("999.0.0+commit.0123abc"), "{message}");
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(next.starts_with("Update adlc-next to ≥ 999.0.0,"), "{next}");
    }
    // The refusal changes neither the state nor the step table.
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
    assert_eq!(std::fs::read(dir.join("step-table.json")).unwrap(), table);
}
