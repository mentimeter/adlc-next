//! The core pushes the run branch after `done` (contract §9.1, "The run branch at done"): one
//! fast-forward push of the run branch, never forced, and never a change to the step's result.
use crate::fixture;

use adlc_core::{
    engine::Engine,
    steps::{Outcome, Step, StepTable},
};
use fixture::{Repo, git};
use serde_json::{Value, json};

const BRANCH: &str = "run/push";

fn engine(repo: &Repo, cloud: bool) -> Engine {
    let steps = ["static-checks", "build", "mutation", "finish"]
        .into_iter()
        .map(|id| Step {
            id,
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise the run branch push without a provider or command runner.",
            check: |_| Outcome::Pass,
            dispatch: None,
        })
        .collect();
    Engine::new(repo.0.clone(), StepTable::new(steps).unwrap()).with_cloud_session(cloud)
}

fn call(engine: &Engine, op: &str) -> Value {
    adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({
            "session": "branch-push-test", "op": op, "request": "Clarify documentation"
        }))
    })
}

/// A repository on the run branch with origin holding `main`, and the given `publication`.
fn setup(publication: Option<Value>) -> (Repo, std::path::PathBuf) {
    let repo = Repo::new();
    let mut config = json!({"signing": {"mode": "unsigned"}});
    if let Some(publication) = publication {
        config["publication"] = publication;
    }
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/config.json", &config.to_string());
    let remote = repo.bare();
    git(&repo.0, &["push", "--quiet", "origin", "main"]);
    git(&repo.0, &["checkout", "--quiet", "-b", BRANCH]);
    (repo, remote)
}

fn remote_branch(remote: &std::path::Path) -> Option<String> {
    let out = git(
        remote,
        &[
            "for-each-ref",
            "--format=%(objectname)",
            &format!("refs/heads/{BRANCH}"),
        ],
    );
    (!out.is_empty()).then_some(out)
}

fn head(repo: &Repo) -> String {
    git(&repo.0, &["rev-parse", "HEAD"])
}

#[test]
fn done_pushes_the_run_branch_once_per_new_head() {
    let (repo, remote) = setup(Some(json!({"pushRunBranch": true})));
    let engine = engine(&repo, false);
    let started = call(&engine, "start");
    assert_eq!(started["step"], "static-checks", "{started}");
    let main = git(&remote, &["rev-parse", "refs/heads/main"]);
    repo.commit("work.txt", "one\n");
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "build", "{reply}");
    assert_eq!(reply["branchPush"]["ok"], true, "{reply}");
    assert_eq!(reply["branchPush"]["head"], head(&repo), "{reply}");
    assert_eq!(remote_branch(&remote), Some(head(&repo)));
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/main"]), main);
    // An unchanged head is not pushed again.
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "mutation", "{reply}");
    assert!(reply.get("branchPush").is_none(), "{reply}");
    // A new commit is pushed by the next done.
    repo.commit("work.txt", "two\n");
    let reply = call(&engine, "done");
    assert_eq!(reply["branchPush"]["ok"], true, "{reply}");
    assert_eq!(remote_branch(&remote), Some(head(&repo)));
}

#[test]
fn the_default_pushes_only_in_a_cloud_session() {
    for (cloud, pushed) in [(false, false), (true, true)] {
        let (repo, remote) = setup(None);
        let engine = engine(&repo, cloud);
        call(&engine, "start");
        repo.commit("work.txt", "one\n");
        let reply = call(&engine, "done");
        assert_eq!(reply["step"], "build", "{reply}");
        assert_eq!(reply.get("branchPush").is_some(), pushed, "{reply}");
        assert_eq!(remote_branch(&remote).is_some(), pushed, "cloud {cloud}");
    }
}

#[test]
fn a_refused_push_is_a_notice_and_never_forces_or_changes_the_step() {
    let (repo, remote) = setup(Some(json!({"pushRunBranch": true})));
    // Origin already holds a run branch that the local branch does not contain.
    let side = repo.commit("side.txt", "side\n");
    git(
        &repo.0,
        &[
            "push",
            "--quiet",
            "origin",
            &format!("{side}:refs/heads/{BRANCH}"),
        ],
    );
    git(&repo.0, &["reset", "--quiet", "--hard", "HEAD~1"]);
    let engine = engine(&repo, false);
    call(&engine, "start");
    repo.commit("work.txt", "one\n");
    let reply = call(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "build", "{reply}");
    assert_eq!(reply["branchPush"]["ok"], false, "{reply}");
    assert!(
        reply["branchPush"]["message"]
            .as_str()
            .unwrap()
            .contains("does not contain"),
        "{reply}"
    );
    assert!(reply["branchPush"]["next"].as_str().is_some(), "{reply}");
    assert_eq!(remote_branch(&remote), Some(side.clone()));
    // The next done tries again, and still never forces.
    let reply = call(&engine, "done");
    assert_eq!(reply["branchPush"]["ok"], false, "{reply}");
    assert_eq!(remote_branch(&remote), Some(side));
}

#[test]
fn a_bad_setting_is_a_notice_and_pushes_nothing() {
    let (repo, remote) = setup(Some(json!({"pushRunBranch": "always"})));
    let engine = engine(&repo, true);
    let started = call(&engine, "start");
    assert_eq!(started["step"], "static-checks", "{started}");
    repo.commit("work.txt", "one\n");
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "build", "{reply}");
    assert_eq!(reply["branchPush"]["ok"], false, "{reply}");
    assert!(
        reply["branchPush"]["message"]
            .as_str()
            .unwrap()
            .contains("publication.pushRunBranch must be \"cloud\", true or false."),
        "{reply}"
    );
    assert_eq!(remote_branch(&remote), None);
}

#[test]
fn without_origin_done_pushes_nothing_and_says_nothing() {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"publication":{"pushRunBranch":true}}"#,
    );
    git(&repo.0, &["checkout", "--quiet", "-b", BRANCH]);
    let engine = engine(&repo, true);
    call(&engine, "start");
    repo.commit("work.txt", "one\n");
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "build", "{reply}");
    assert!(reply.get("branchPush").is_none(), "{reply}");
}

#[test]
fn a_refused_done_still_pushes_the_commits() {
    let (repo, remote) = setup(Some(json!({"pushRunBranch": true})));
    let steps = ["static-checks", "finish"]
        .into_iter()
        .map(|id| Step {
            id,
            instruction: "Call done.",
            may_write: &[],
            why: "A check that is not ready yet.",
            check: |_| Outcome::NotReady {
                message: "Not ready yet.".into(),
                next: "Fix it, then call done.".into(),
            },
            dispatch: None,
        })
        .collect();
    let engine = Engine::new(repo.0.clone(), StepTable::new(steps).unwrap());
    call(&engine, "start");
    repo.commit("work.txt", "one\n");
    let reply = call(&engine, "done");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert_eq!(reply["branchPush"]["ok"], true, "{reply}");
    assert_eq!(remote_branch(&remote), Some(head(&repo)));
}

/// Origin's run branch changes on the host after the first push, as GitHub's "Update branch"
/// does while review runs (contract §9.3, "The run branch"). A clean update from the default
/// branch waits for the certificate; any other change keeps the refusal. The local branch never
/// gets a merge.
#[test]
fn a_change_on_origin_after_the_push_waits_only_for_a_clean_update() {
    use crate::host_update::{OriginChange, change_origin, merges};
    for (change, deferred) in [
        (OriginChange::UpdateMerge, true),
        (OriginChange::TwoUpdateMerges, true),
        (OriginChange::HandEditedMerge, false),
        (OriginChange::OtherBranchMerge, false),
        (OriginChange::Rebase, false),
    ] {
        let (repo, remote) = setup(Some(json!({"pushRunBranch": true})));
        let engine = engine(&repo, false);
        call(&engine, "start");
        repo.commit("work.txt", "one\n");
        let reply = call(&engine, "done");
        assert_eq!(reply["branchPush"]["ok"], true, "{change:?}: {reply}");
        let reply = call(&engine, "done");
        assert_eq!(reply["step"], "mutation", "{change:?}: {reply}");
        let tip = change_origin(&remote, BRANCH, change);
        let local = repo.commit("work.txt", "two\n");
        let reply = call(&engine, "done");
        assert_eq!(reply["step"], "finish", "{change:?}: {reply}");
        assert_eq!(reply["branchPush"]["ok"], deferred, "{change:?}: {reply}");
        let message = reply["branchPush"]["message"].as_str().unwrap_or_default();
        if deferred {
            assert_eq!(
                reply["branchPush"]["deferred"], "update-merge",
                "{change:?}: {reply}"
            );
            assert_eq!(reply["branchPush"]["head"], local, "{change:?}: {reply}");
            assert!(message.contains(&tip), "{change:?}: {reply}");
        } else {
            assert!(
                reply["branchPush"].get("deferred").is_none(),
                "{change:?}: {reply}"
            );
            assert!(
                message.contains("not a clean update"),
                "{change:?}: {reply}"
            );
        }
        // Nothing moves on origin, and the local branch stays linear.
        assert_eq!(remote_branch(&remote), Some(tip), "{change:?}");
        assert_eq!(head(&repo), local, "{change:?}");
        assert!(merges(&repo.0, "main..HEAD").is_empty(), "{change:?}");
    }
}
