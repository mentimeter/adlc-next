//! Certificate integration through the public engine and a no-write step.
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixtures;
use adlc_core::engine::Engine;
use adlc_core::steps::{Outcome, Step, StepTable};
use fixtures::{Repo, git};
use serde_json::{Value, json};

fn engine(repo: &Repo) -> Engine {
    unsigned(&repo.0);
    Engine::new(
        repo.0.clone(),
        StepTable::new(vec![Step {
            id: "no-write",
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise a no-signal run.",
            check: |_| Outcome::Pass,
            dispatch: None,
        }])
        .unwrap(),
    )
}
fn unsigned(repo: &std::path::Path) {
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"}}"#,
    )
    .unwrap();
    let exclude = repo.join(".git/info/exclude");
    let mut contents = std::fs::read_to_string(&exclude).unwrap_or_default();
    contents.push_str("\n.adlc/config.json\n");
    std::fs::write(exclude, contents).unwrap();
}
fn ask(engine: &Engine, op: &str) -> Value {
    adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({"session": "test", "op": op, "request": "Check the change"}))
    })
}
fn finish(repo: &Repo) -> (Engine, String) {
    let engine = engine(repo);
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_string();
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(ask(&engine, "status")["finished"], true);
    (engine, run)
}
fn events(repo: &Repo, run: &str) -> Vec<Value> {
    std::fs::read_to_string(
        repo.0
            .join(".git/adlc-next/runs")
            .join(run)
            .join("log.jsonl"),
    )
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .filter(|v: &Value| {
        v["event"]
            .as_str()
            .is_some_and(|s| s.starts_with("certificate"))
    })
    .collect()
}

#[test]
fn no_signal_writes_one_minimal_statement() {
    let repo = Repo::new();
    let head = git(&repo.0, &["rev-parse", "HEAD"]);
    let (engine, run) = finish(&repo);
    let reference = format!("refs/adlc/cert/{run}");
    let tip = git(&repo.0, &["rev-parse", &reference]);
    assert_eq!(git(&repo.0, &["rev-list", "--count", &reference]), "1");
    assert_eq!(
        git(&repo.0, &["ls-tree", "-r", "--name-only", &reference]),
        "statement.json"
    );
    let st: Value = serde_json::from_str(&git(
        &repo.0,
        &["show", &format!("{reference}:statement.json")],
    ))
    .unwrap();
    assert_eq!(st["predicate"]["step"], "minimal");
    assert_eq!(st["subject"][0]["digest"]["gitCommit"], head);
    assert_eq!(git(&repo.0, &["status", "--porcelain"]), "");
    assert_eq!(git(&repo.0, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git(
            &repo.0,
            &["rev-parse", &format!("refs/adlc/reviewed/{run}")]
        ),
        head
    );
    assert_eq!(ask(&engine, "done")["ok"], true);
    assert_eq!(git(&repo.0, &["rev-parse", &reference]), tip);
    assert_eq!(git(&repo.0, &["rev-list", "--count", &reference]), "1");
    assert_eq!(events(&repo, &run).len(), 1);
}

#[test]
fn no_remote_is_logged_and_run_finishes() {
    let repo = Repo::new();
    let (_, run) = finish(&repo);
    let log = events(&repo, &run);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["pushed"], false);
    assert!(log[0]["next"].as_str().unwrap().contains("git push origin"));
}

#[test]
fn push_failure_refuses_done_and_retry_publishes() {
    let repo = Repo::new();
    git(
        &repo.0,
        &[
            "remote",
            "add",
            "origin",
            repo.0.join("missing.git").to_str().unwrap(),
        ],
    );
    let engine = engine(&repo);
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_string();
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("git push origin")
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Then retry done.")
    );
    assert_eq!(ask(&engine, "status")["finished"], false);
    let log = events(&repo, &run);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["pushed"], false);
    assert!(log[0]["message"].as_str().unwrap().contains("missing.git"));
    assert!(log[0]["next"].as_str().unwrap().contains("git push origin"));
    assert_eq!(
        git(
            &repo.0,
            &["rev-list", "--count", &format!("refs/adlc/cert/{run}")]
        ),
        "1"
    );
    let reference = format!("refs/adlc/cert/{run}");
    let tip = git(&repo.0, &["rev-parse", &reference]);
    git(&repo.0, &["remote", "remove", "origin"]);
    let remote = repo.bare();
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(ask(&engine, "status")["finished"], true);
    assert_eq!(git(&repo.0, &["rev-parse", &reference]), tip);
    assert_eq!(git(&repo.0, &["rev-list", "--count", &reference]), "1");
    assert_eq!(git(&remote, &["rev-parse", &reference]), tip);
    assert_eq!(events(&repo, &run).len(), 2);
}

#[test]
fn unborn_head_is_logged_and_run_finishes() {
    let repo = Repo::empty();
    let (_, run) = finish(&repo);
    let log = events(&repo, &run);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["event"], "certificate-skipped");
    assert!(!log[0]["message"].as_str().unwrap().is_empty());
    assert!(!log[0]["next"].as_str().unwrap().is_empty());
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[test]
fn certificate_event_has_numeric_timestamp() {
    let repo = Repo::new();
    let (_, run) = finish(&repo);
    assert!(events(&repo, &run)[0]["ts"].is_number());
}

#[test]
fn certificate_binds_patch_id_to_origin_default_branch() {
    let source = Repo::new();
    let remote = source.bare();
    git(&source.0, &["push", "origin", "main"]);
    let clone = source.0.join("clone");
    git(
        &source.0,
        &[
            "clone",
            "--quiet",
            "--no-local",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    for (key, value) in [
        ("user.name", "Test Author"),
        ("user.email", "author@example.org"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&clone, &["config", key, value]);
    }
    assert_eq!(
        git(&clone, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
        "refs/remotes/origin/main"
    );
    git(&clone, &["checkout", "-q", "-b", "change"]);
    std::fs::write(clone.join("change.txt"), "synthetic change\n").unwrap();
    git(&clone, &["add", "change.txt"]);
    git(
        &clone,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "change"],
    );
    let diff = fixtures::git_bytes(&clone, &["diff", "origin/HEAD...HEAD"], &[]);
    let expected = String::from_utf8(fixtures::git_bytes(
        &clone,
        &["patch-id", "--stable"],
        &diff,
    ))
    .unwrap();
    let expected = expected.split_whitespace().next().unwrap();
    // The outer fixture owns and cleans up the clone as well.
    unsigned(&clone);
    let engine = Engine::new(
        clone.clone(),
        StepTable::new(vec![Step {
            id: "no-write",
            instruction: "Call done.",
            may_write: &[],
            why: "Check the certificate.",
            check: |_| Outcome::Pass,
            dispatch: None,
        }])
        .unwrap(),
    );
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_string();
    assert_eq!(ask(&engine, "done")["ok"], true);
    let st: Value = serde_json::from_str(&git(
        &clone,
        &["show", &format!("refs/adlc/cert/{run}:statement.json")],
    ))
    .unwrap();
    assert_eq!(
        st["subject"][0]["digest"]["patchId"].as_str(),
        Some(expected)
    );
}

#[test]
fn certificate_uses_run_branch_after_checkout() {
    let repo = Repo::new();
    let main = git(&repo.0, &["rev-parse", "main"]);
    let engine = engine(&repo);
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_string();
    git(&repo.0, &["checkout", "-q", "-b", "other"]);
    let other = repo.commit("other.txt", "another branch\n");
    assert_ne!(main, other);
    let reply = adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({"session": "test", "op": "done", "run": run}))
    });
    assert_eq!(reply["ok"], true, "{reply}");
    let st: Value = serde_json::from_str(&git(
        &repo.0,
        &["show", &format!("refs/adlc/cert/{run}:statement.json")],
    ))
    .unwrap();
    assert_eq!(st["subject"][0]["digest"]["gitCommit"], main);
    assert_eq!(
        git(
            &repo.0,
            &["rev-parse", &format!("refs/adlc/reviewed/{run}")]
        ),
        main
    );
    assert_eq!(git(&repo.0, &["rev-parse", "HEAD"]), other);
}

fn tail_engine(repo: &Repo) -> Engine {
    unsigned(&repo.0);
    Engine::new(
        repo.0.clone(),
        StepTable::new(vec![
            Step {
                id: "no-write",
                instruction: "Call done.",
                may_write: &[],
                why: "Check closing.",
                check: |_| Outcome::Pass,
                dispatch: None,
            },
            Step {
                id: "pull-request",
                instruction: "Call done.",
                may_write: &[],
                why: "Check tail.",
                check: |_| Outcome::Pass,
                dispatch: None,
            },
        ])
        .unwrap(),
    )
}
#[test]
fn certificate_precedes_pull_request() {
    let repo = Repo::new();
    let engine = tail_engine(&repo);
    let start = ask(&engine, "start");
    let run = start["run"].as_str().unwrap();
    assert_eq!(ask(&engine, "done")["step"], "pull-request");
    assert_eq!(events(&repo, run).len(), 1);
    assert_eq!(ask(&engine, "status")["finished"], false);
}
#[test]
fn pull_request_pass_does_not_close_twice() {
    let repo = Repo::new();
    let engine = tail_engine(&repo);
    let start = ask(&engine, "start");
    let run = start["run"].as_str().unwrap();
    ask(&engine, "done");
    ask(&engine, "done");
    assert_eq!(ask(&engine, "status")["finished"], true);
    assert_eq!(events(&repo, run).len(), 1);
}

#[test]
fn retry_after_pushed_certificate_with_unsaved_state_reuses_the_chain() {
    let repo = Repo::new();
    let remote = repo.bare();
    let engine = tail_engine(&repo);
    let started = ask(&engine, "start");
    let run = started["run"].as_str().unwrap();
    let common = repo.0.join(".git");
    let before = adlc_core::state::load(&common, run).unwrap();
    assert_eq!(ask(&engine, "done")["step"], "pull-request");
    assert_eq!(events(&repo, run).last().unwrap()["pushed"], true);
    let reference = format!("refs/adlc/cert/{run}");
    let tip = git(&remote, &["rev-parse", &reference]);
    adlc_core::state::save_atomic(&adlc_core::state::run_dir(&common, run), &before).unwrap();
    assert_eq!(ask(&engine, "done")["step"], "pull-request");
    assert_eq!(git(&remote, &["rev-parse", &reference]), tip);
    assert_eq!(git(&repo.0, &["rev-list", "--count", &reference]), "1");
    ask(&engine, "done");
    assert_eq!(ask(&engine, "status")["finished"], true);
}
