//! An open run keeps its own history linear (contract §7.2, "Rules for `done`: a merge in an
//! open run"). `done` refuses a merge commit made after `start`, so no check or review reads
//! changes that came in from another branch.
use crate::fixture::{Repo, git};
use crate::host_update::advance_main;
use adlc_core::{
    engine::Engine,
    steps::{Outcome, Step, StepTable},
};
use serde_json::{Value, json};

const BRANCH: &str = "run/merge";

fn engine(repo: &Repo) -> Engine {
    let steps = ["static-checks", "build", "review", "finish"]
        .into_iter()
        .map(|id| Step {
            id,
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise the merge check of done without a provider or command runner.",
            check: |_| Outcome::Pass,
            dispatch: None,
        })
        .collect();
    Engine::new(repo.0.clone(), StepTable::new(steps).unwrap())
}

fn call(engine: &Engine, op: &str) -> Value {
    adlc_models::stub::without_provider_env(|| {
        engine.handle(
            &json!({"session": "run-merge-test", "op": op, "request": "Clarify documentation"}),
        )
    })
}

/// A run branch with origin holding `main`. With `merged_before_start`, the branch already holds
/// a merge of `main` when the run starts.
fn setup(merged_before_start: bool) -> (Repo, std::path::PathBuf) {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/config.json", r#"{"signing":{"mode":"unsigned"}}"#);
    let remote = repo.bare();
    git(&repo.0, &["push", "--quiet", "origin", "main"]);
    git(&repo.0, &["checkout", "--quiet", "-b", BRANCH]);
    repo.commit("work.txt", "one\n");
    if merged_before_start {
        advance_main(&remote, "early.txt", "early main update\n");
        git(&repo.0, &["fetch", "--quiet", "origin"]);
        git(
            &repo.0,
            &[
                "merge",
                "--quiet",
                "--no-ff",
                "--no-edit",
                "--no-gpg-sign",
                "origin/main",
            ],
        );
    }
    (repo, remote)
}

#[test]
fn done_refuses_a_merge_made_after_start() {
    // (the branch held a merge before start, a merge is made in the run, done refuses)
    for (merged_before_start, merged_in_run, refused) in [
        (false, false, false),
        (true, false, false),
        (false, true, true),
        (true, true, true),
    ] {
        let case = format!("before start {merged_before_start}, in run {merged_in_run}");
        let (repo, remote) = setup(merged_before_start);
        let engine = engine(&repo);
        let started = call(&engine, "start");
        assert_eq!(started["step"], "static-checks", "{case}: {started}");
        let reply = call(&engine, "done");
        assert_eq!(reply["step"], "build", "{case}: {reply}");
        let before = git(&repo.0, &["rev-parse", "HEAD"]);
        if merged_in_run {
            advance_main(&remote, "main-update.txt", "main update\n");
            git(&repo.0, &["fetch", "--quiet", "origin"]);
            git(
                &repo.0,
                &[
                    "merge",
                    "--quiet",
                    "--no-ff",
                    "--no-edit",
                    "--no-gpg-sign",
                    "origin/main",
                ],
            );
        }
        let reply = call(&engine, "done");
        if !refused {
            assert_eq!(reply["step"], "review", "{case}: {reply}");
            continue;
        }
        assert_eq!(reply["ok"], false, "{case}: {reply}");
        assert_eq!(reply["refusal"]["code"], "run-merge", "{case}: {reply}");
        let merge = git(&repo.0, &["rev-parse", "HEAD"]);
        let message = reply["refusal"]["message"].as_str().unwrap();
        assert!(message.contains(&merge[..12]), "{case}: {reply}");
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(
            next.contains(&format!("git reset --keep {before}")),
            "{case}: {reply}"
        );
        assert!(next.contains("adlc-next move"), "{case}: {reply}");
        // The step did not pass: after the merge is gone, the same step passes.
        git(&repo.0, &["reset", "--quiet", "--keep", &before]);
        let reply = call(&engine, "done");
        assert_eq!(reply["step"], "review", "{case}: {reply}");
    }
}
