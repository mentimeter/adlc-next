#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod repo_fixture;

use adlc_core::engine::Engine;
use adlc_core::steps::{CheckCtx, Dispatch, Outcome, Step, StepTable};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;

fn entries(dir: &Path) -> BTreeSet<std::ffi::OsString> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect()
}

fn block_persistence(ctx: &CheckCtx, file: &str) -> Option<Dispatch> {
    // Packet creation happens after the other startup writes. Fail only the
    // subsequent persistence call, without permissions or timing assumptions.
    assert!(ctx.state_dir.join("base").is_file());
    assert!(ctx.state_dir.join("step-table.json").is_file());
    assert_eq!(
        std::fs::read_to_string(ctx.state_dir.join("request.txt")).unwrap(),
        "Export rows"
    );
    assert!(!ctx.state_dir.join("state.json").exists());
    std::fs::create_dir(ctx.state_dir.join(file)).unwrap();
    None
}

fn block_state(ctx: &CheckCtx) -> Option<Dispatch> {
    block_persistence(ctx, "state.json")
}

fn block_log(ctx: &CheckCtx) -> Option<Dispatch> {
    // State persistence can succeed; appending the log must then fail.
    block_persistence(ctx, "log.jsonl")
}

fn engine(repo: &Path, dispatch: Option<fn(&CheckCtx) -> Option<Dispatch>>) -> Engine {
    Engine::new(
        repo.to_path_buf(),
        StepTable::new(vec![Step {
            id: "custom",
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise startup persistence failures.",
            check: |_| Outcome::Pass,
            dispatch,
        }])
        .unwrap(),
    )
}

fn persistence_failure_leaves_no_run_directory(dispatch: fn(&CheckCtx) -> Option<Dispatch>) {
    let repo = repo_fixture::Repo::new();
    let runs = repo.0.join(".git/adlc-next/runs");
    let existing = runs.join("existing-run");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("keep"), "preserve this run\n").unwrap();
    let before = entries(&runs);
    let request = json!({"op":"start", "session":"s-1", "request":"Export rows"});
    let failing = engine(&repo.0, Some(dispatch));

    for _ in 0..2 {
        let reply = failing.handle(&request);
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["refusal"]["code"], "state-io", "{reply}");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Could not write the run state at "),
            "start must reach persistence before failing: {reply}"
        );
        assert_eq!(entries(&runs), before, "failed start left a partial run");
        assert_eq!(
            std::fs::read_to_string(existing.join("keep")).unwrap(),
            "preserve this run\n"
        );
    }

    let reply = engine(&repo.0, None).handle(&request);
    assert_eq!(reply["ok"], true, "{reply}");
    let dir = runs.join(reply["run"].as_str().unwrap());
    assert!(dir.join("state.json").is_file());
    assert!(dir.join("log.jsonl").is_file());
    assert_eq!(entries(&runs).len(), before.len() + 1);
}

#[test]
fn start_state_persistence_failure_leaves_no_run_directory() {
    persistence_failure_leaves_no_run_directory(block_state);
}

#[test]
fn start_log_persistence_failure_leaves_no_run_directory() {
    persistence_failure_leaves_no_run_directory(block_log);
}

#[test]
fn failed_start_does_not_list_the_repository_on_the_dashboard() {
    let repo = repo_fixture::Repo::new();
    let list = repo.0.join(".git/personal-state/repos.json");
    let request = json!({"op":"start", "session":"s-1", "request":"Export rows"});

    let reply = engine(&repo.0, Some(block_state))
        .with_repo_list(Some(list.clone()))
        .handle(&request);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        !list.exists(),
        "a failed start must not list the repository"
    );

    let reply = engine(&repo.0, None)
        .with_repo_list(Some(list.clone()))
        .handle(&request);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(list.is_file(), "a persisted start lists the repository");
}
