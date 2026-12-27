//! ADLC pushes the run branch after `done` (contract §9.1, "The run branch at done"): one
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
    {
        engine.handle(&json!({
            "session": "branch-push-test", "op": op, "request": "Clarify documentation"
        }))
    }
}

/// A repository on the run branch with origin holding `main`, and the given `publication`.
fn setup(publication: Option<Value>) -> (Repo, std::path::PathBuf) {
    setup_with(publication, None)
}

/// [`setup`], with the base's `commit` section.
fn setup_with(publication: Option<Value>, commit: Option<Value>) -> (Repo, std::path::PathBuf) {
    let repo = Repo::new();
    let mut config = json!({"signing": {"mode": "unsigned"}});
    if let Some(publication) = publication {
        config["publication"] = publication;
    }
    if let Some(commit) = commit {
        config["commit"] = commit;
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

/// A `done` that adds only run data pushes nothing, and the next `done` that changes another
/// path pushes the skipped commits too. A row lists commits, each followed by a `done`, and says
/// whether that `done` pushes. `{run}` stands for the folder that the run id names under `.adlc/changes/`.
#[test]
fn a_done_that_adds_only_run_data_pushes_nothing() {
    /// A name, whether origin holds the run branch at the start, and the commits.
    type Row = (&'static str, bool, &'static [(&'static str, bool)]);
    const ROWS: &[Row] = &[
        (
            "run data after a push",
            false,
            &[
                ("work.txt", true),
                ("{run}/questions.json", false),
                ("{run}/review-r1-tests.json", false),
            ],
        ),
        (
            "a later change pushes the skipped run data too",
            false,
            &[
                ("work.txt", true),
                ("{run}/questions.json", false),
                ("work.txt", true),
            ],
        ),
        (
            "run data before any push, with no run branch on origin",
            false,
            &[("{run}/spec.md", false), ("work.txt", true)],
        ),
        (
            "run data before any push, with a run branch on origin",
            true,
            &[("{run}/spec.md", false), ("work.txt", true)],
        ),
        (
            "practices.json is run data",
            false,
            &[("work.txt", true), ("{run}/practices.json", false)],
        ),
        (
            "an unlisted file in the run folder counts",
            false,
            &[("work.txt", true), ("{run}/notes.json", true)],
        ),
        (
            "another run's folder counts",
            false,
            &[
                ("work.txt", true),
                (".adlc/changes/other-run/questions.json", true),
            ],
        ),
    ];
    for (name, origin_holds_branch, commits) in ROWS {
        let (repo, remote) = setup(Some(json!({"pushRunBranch": true})));
        if *origin_holds_branch {
            git(
                &repo.0,
                &[
                    "push",
                    "--quiet",
                    "origin",
                    &format!("HEAD:refs/heads/{BRANCH}"),
                ],
            );
        }
        let engine = engine(&repo, false);
        let started = call(&engine, "start");
        // A folder named by the run id is the run's folder without a committed ticket.
        let folder = started["run"].as_str().unwrap().to_owned();
        let mut pushed = remote_branch(&remote);
        for (index, (path, pushes)) in commits.iter().enumerate() {
            let path = path.replace("{run}", &format!(".adlc/changes/{folder}"));
            std::fs::create_dir_all(repo.0.join(&path).parent().unwrap()).unwrap();
            repo.commit(&path, &format!("{index}\n"));
            let reply = call(&engine, "done");
            assert_eq!(reply["ok"], true, "{name}: {reply}");
            assert_eq!(
                reply.get("branchPush").is_some(),
                *pushes,
                "{name}: {reply}"
            );
            if *pushes {
                pushed = Some(head(&repo));
            }
            assert_eq!(remote_branch(&remote), pushed, "{name}: commit {index}");
        }
    }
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

#[test]
fn an_update_merge_on_origin_defers_the_push_without_a_failure() {
    let (repo, remote) = setup(Some(json!({"pushRunBranch": true})));
    let engine = engine(&repo, false);
    call(&engine, "start");
    repo.commit("work.txt", "one\n");
    assert_eq!(call(&engine, "done")["branchPush"]["ok"], true);
    // A person presses Update branch on the host: origin's run branch merges origin's
    // default branch, which moved on.
    git(&repo.0, &["checkout", "--quiet", "main"]);
    repo.commit("main.txt", "main\n");
    git(&repo.0, &["push", "--quiet", "origin", "main"]);
    git(&repo.0, &["checkout", "--quiet", "--detach", BRANCH]);
    git(
        &repo.0,
        &["merge", "--quiet", "--no-edit", "--no-ff", "main"],
    );
    let update = head(&repo);
    git(
        &repo.0,
        &[
            "push",
            "--quiet",
            "origin",
            &format!("HEAD:refs/heads/{BRANCH}"),
        ],
    );
    git(&repo.0, &["checkout", "--quiet", BRANCH]);
    repo.commit("work.txt", "two\n");
    let reply = call(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["branchPush"]["ok"], true, "{reply}");
    assert_eq!(reply["branchPush"]["deferred"], "update-merge", "{reply}");
    assert_eq!(reply["branchPush"]["head"], head(&repo), "{reply}");
    assert_eq!(remote_branch(&remote), Some(update));
}

#[test]
fn a_commit_subject_that_breaks_the_pattern_refuses_done_and_is_never_pushed() {
    let (repo, remote) = setup_with(
        Some(json!({"pushRunBranch": true})),
        Some(json!({"subjectPattern": "^(feat|fix|docs): "})),
    );
    let engine = engine(&repo, false);
    let started = call(&engine, "start");
    assert_eq!(started["step"], "static-checks", "{started}");
    repo.commit("work.txt", "one\n");
    let reply = call(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "commit-subject", "{reply}");
    assert!(reply.get("branchPush").is_none(), "{reply}");
    assert_eq!(remote_branch(&remote), None);
    // A subject that matches lets the step pass, and ADLC pushes it.
    git(
        &repo.0,
        &[
            "commit",
            "--quiet",
            "--amend",
            "--no-gpg-sign",
            "-m",
            "docs: clarify work",
        ],
    );
    let reply = call(&engine, "done");
    assert_eq!(reply["step"], "build", "{reply}");
    assert_eq!(remote_branch(&remote), Some(head(&repo)));
}
