//! Certificate integration through the public engine and a no-write step.
use crate::fixture as fixtures;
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
        r#"{"signing":{"mode":"unsigned"},"worktree":{"mode":"off"}}"#,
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
    assert!(
        log[0]["next"]
            .as_str()
            .unwrap()
            .starts_with("Ask the owner")
    );
    assert!(!log[0]["next"].as_str().unwrap().contains("refs/heads/"));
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
            .contains("`, then retry done.")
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
fn deleted_run_branch_leaves_no_usage_ref() {
    let repo = Repo::new();
    let engine = engine(&repo);
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_owned();
    git(&repo.0, &["checkout", "-q", "-b", "other"]);
    git(&repo.0, &["branch", "-D", "main"]);
    adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({"session":"test","op":"done","run":run}))
    });
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
    assert_eq!(
        events(&repo, &run).last().unwrap()["event"],
        "certificate-skipped"
    );
}

#[test]
fn invalid_signing_settings_leave_no_usage_ref() {
    let repo = Repo::new();
    let engine = engine(&repo);
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_owned();
    std::fs::write(
        repo.0.join(".adlc/config.json"),
        r#"{"signing":{"mode":"invalid"}}"#,
    )
    .unwrap();
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "signing-config", "{reply}");
    assert!(
        git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty(),
        "{run}"
    );
}

#[test]
fn retry_close_does_not_store_another_usage_blob() {
    let repo = Repo::new();
    repo.bare();
    let engine = tail_engine(&repo);
    let start = ask(&engine, "start");
    let run = start["run"].as_str().unwrap();
    let common = repo.0.join(".git");
    let state = adlc_core::state::load(&common, run).unwrap();
    assert_eq!(ask(&engine, "done")["step"], "pull-request");
    let reference = format!("refs/adlc/evidence/{}/{run}", adlc_evidence::shard(run));
    let before = git(&repo.0, &["rev-parse", &reference]);
    let cert = git(&repo.0, &["rev-parse", &format!("refs/adlc/cert/{run}")]);
    std::fs::write(
        adlc_core::state::run_dir(&common, run).join("spend.jsonl"),
        format!(
            "{}\n",
            json!({"step":"synthetic","tokens_in":7,"tokens_out":2,"cost_usd":0})
        ),
    )
    .unwrap();
    adlc_core::state::save_atomic(&adlc_core::state::run_dir(&common, run), &state).unwrap();
    assert_eq!(ask(&engine, "done")["step"], "pull-request");
    assert_eq!(git(&repo.0, &["rev-parse", &reference]), before);
    assert_eq!(
        git(&repo.0, &["rev-parse", &format!("refs/adlc/cert/{run}")]),
        cert
    );
}

#[test]
fn unborn_checkout_with_existing_run_branch_has_usage_if_closed() {
    let repo = Repo::new();
    let engine = engine(&repo);
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_owned();
    git(&repo.0, &["checkout", "--orphan", "unborn"]);
    adlc_models::stub::without_provider_env(|| {
        engine.handle(&json!({"session":"test","op":"done","run":run}))
    });
    let reference = format!("refs/adlc/cert/{run}");
    if git(&repo.0, &["for-each-ref", &reference]).is_empty() {
        assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
    } else {
        let st: Value = serde_json::from_str(&git(
            &repo.0,
            &["show", &format!("{reference}:statement.json")],
        ))
        .unwrap();
        assert!(
            st["predicate"]["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == "usage")
        );
    }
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
    // Start before adding work: this scenario checks a normal certificate.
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
    std::fs::write(clone.join("change.txt"), "synthetic change\n").unwrap();
    git(&clone, &["add", "change.txt"]);
    git(
        &clone,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "change"],
    );
    let diff = fixtures::git_bytes(&clone, &["diff", "origin/HEAD...HEAD"], &[]);
    let expected = String::from_utf8(fixtures::git_bytes(
        &clone,
        &["patch-id", "--verbatim"],
        &diff,
    ))
    .unwrap();
    let expected = expected.split_whitespace().next().unwrap();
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

fn feature_repo() -> (Repo, std::path::PathBuf) {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&repo.0, &["checkout", "-q", "-b", "feature"]);
    (repo, remote)
}

#[test]
fn certificate_pushes_run_branch_at_certified_commit() {
    let (repo, remote) = feature_repo();
    let head = repo.commit("feature.txt", "synthetic feature\n");
    let engine = tail_engine(&repo);
    let started = ask(&engine, "start");
    let run = started["run"].as_str().unwrap();
    let reply = ask(&engine, "done");
    assert_eq!(reply["step"], "pull-request", "{reply}");
    let st: Value = serde_json::from_str(&git(
        &remote,
        &["show", &format!("refs/adlc/cert/{run}:statement.json")],
    ))
    .unwrap();
    assert_eq!(st["subject"][0]["digest"]["gitCommit"], head);
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/feature"]), head);
    assert_eq!(git(&repo.0, &["rev-parse", "HEAD"]), head);
    assert_eq!(events(&repo, run).last().unwrap()["pushed"], true);
    assert!(
        events(&repo, run).last().unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("branch `feature` were pushed")
    );
    assert!(
        !fixtures::output(&repo.0, &["config", "--get", "branch.feature.remote"], &[])
            .status
            .success()
    );
    assert!(
        !fixtures::output(&repo.0, &["config", "--get", "branch.feature.merge"], &[])
            .status
            .success()
    );
    let state = adlc_core::state::load(&repo.0.join(".git"), run).unwrap();
    let state = serde_json::to_value(state).unwrap();
    assert!(!state.to_string().contains("refs/heads/feature"));
}

#[test]
fn start_does_not_push_the_run_branch() {
    let (repo, remote) = feature_repo();
    let engine = tail_engine(&repo);
    assert_eq!(ask(&engine, "start")["ok"], true);
    assert!(git(&remote, &["for-each-ref", "refs/heads/feature"]).is_empty());
}

#[test]
fn certificate_fast_forwards_older_remote_branch() {
    let (repo, remote) = feature_repo();
    git(&repo.0, &["push", "origin", "feature"]);
    let head = repo.commit("feature.txt", "synthetic feature\n");
    let engine = tail_engine(&repo);
    ask(&engine, "start");
    let reply = ask(&engine, "done");
    assert_eq!(reply["step"], "pull-request", "{reply}");
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/feature"]), head);
}

#[test]
fn diverged_remote_branch_refuses_and_pushes_nothing() {
    let (repo, remote) = feature_repo();
    git(&repo.0, &["checkout", "-q", "-b", "sibling"]);
    let sibling = repo.commit("sibling.txt", "synthetic sibling\n");
    git(&repo.0, &["push", "origin", "HEAD:refs/heads/feature"]);
    git(&repo.0, &["checkout", "-q", "feature"]);
    let head = repo.commit("feature.txt", "synthetic feature\n");
    let engine = tail_engine(&repo);
    let started = ask(&engine, "start");
    let run = started["run"].as_str().unwrap();
    let before = git(&remote, &["for-each-ref", "refs/adlc/"]);
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert_eq!(next.matches("Then retry done.").count(), 1, "{reply}");
    for text in ["feature", "new run", "Then retry done"] {
        assert!(next.contains(text), "{reply}");
    }
    assert!(!next.contains("git push"), "{reply}");
    assert!(!next.contains("rebase"), "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!("origin's `feature` is at `{sibling}`")),
        "{reply}"
    );
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/feature"]), sibling);
    assert_eq!(git(&remote, &["for-each-ref", "refs/adlc/"]), before);
    assert!(git(&remote, &["for-each-ref", &format!("refs/adlc/cert/{run}")]).is_empty());
    assert_eq!(ask(&engine, "status")["finished"], false);
    git(&remote, &["update-ref", "-d", "refs/heads/feature"]);
    let reply = ask(&engine, "done");
    assert_eq!(reply["step"], "pull-request", "{reply}");
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/feature"]), head);
}

#[test]
fn remote_branch_ahead_of_certificate_refuses() {
    let (repo, remote) = feature_repo();
    git(&repo.0, &["checkout", "-q", "-b", "ahead"]);
    let ahead = repo.commit("ahead.txt", "synthetic ahead\n");
    git(&repo.0, &["push", "origin", "HEAD:refs/heads/feature"]);
    git(&repo.0, &["checkout", "-q", "feature"]);
    let engine = tail_engine(&repo);
    let started = ask(&engine, "start");
    let run = started["run"].as_str().unwrap();
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/feature"]), ahead);
    assert!(git(&remote, &["for-each-ref", &format!("refs/adlc/cert/{run}")]).is_empty());
}

#[test]
fn retry_republishes_branch_when_it_differs() {
    let (repo, remote) = feature_repo();
    let head = repo.commit("feature.txt", "synthetic feature\n");
    let engine = tail_engine(&repo);
    let started = ask(&engine, "start");
    let run = started["run"].as_str().unwrap();
    let common = repo.0.join(".git");
    let before = adlc_core::state::load(&common, run).unwrap();
    assert_eq!(ask(&engine, "done")["step"], "pull-request");
    let reference = format!("refs/adlc/cert/{run}");
    let tip = git(&remote, &["rev-parse", &reference]);
    // Simulate owner intervention after publication but before state was saved.
    git(
        &repo.0,
        &["push", "origin", "main:refs/heads/feature", "--force"],
    );
    adlc_core::state::save_atomic(&adlc_core::state::run_dir(&common, run), &before).unwrap();
    let reply = ask(&engine, "done");
    assert_eq!(reply["step"], "pull-request", "{reply}");
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/feature"]), head);
    assert_eq!(git(&remote, &["rev-parse", &reference]), tip);
    assert_eq!(git(&repo.0, &["rev-list", "--count", &reference]), "1");
}

fn default_branch_is_left_out(origin_head: bool) {
    let repo = Repo::new();
    let remote = repo.bare();
    let main = git(&repo.0, &["rev-parse", "HEAD"]);
    git(&repo.0, &["push", "origin", "main"]);
    if origin_head {
        git(
            &repo.0,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
    }
    repo.commit("local.txt", "synthetic local change\n");
    let engine = tail_engine(&repo);
    let started = ask(&engine, "start");
    let run = started["run"].as_str().unwrap();
    let reply = ask(&engine, "done");
    assert_eq!(reply["step"], "pull-request", "{reply}");
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/main"]), main);
    assert!(!git(&remote, &["for-each-ref", &format!("refs/adlc/cert/{run}")]).is_empty());
    assert_eq!(events(&repo, run).last().unwrap()["pushed"], true);
    let message = events(&repo, run).last().unwrap()["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        message.contains("left out") && message.contains("default branch"),
        "{message}"
    );
}

#[test]
fn default_branch_is_not_pushed() {
    default_branch_is_left_out(true);
}

#[test]
fn default_branch_without_origin_head_is_not_pushed() {
    default_branch_is_left_out(false);
}

#[test]
fn stale_origin_head_still_excludes_destinations_default_branch() {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&repo.0, &["push", "origin", "main:main", "main:other"]);
    git(
        &repo.0,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/other",
        ],
    );
    let main = git(&remote, &["rev-parse", "main"]);
    let engine = tail_engine(&repo);
    ask(&engine, "start");
    repo.commit("change.txt", "synthetic change\n");
    let reply = ask(&engine, "done");
    assert_eq!(reply["step"], "pull-request", "{reply}");
    assert_eq!(git(&remote, &["rev-parse", "main"]), main);
}

fn rejected_push_retry(branch: &str) {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&repo.0, &["push", "origin", "main"]);
    git(
        &repo.0,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    if branch != "main" {
        git(&repo.0, &["checkout", "-q", "-b", branch]);
    }
    let engine = tail_engine(&repo);
    let start = ask(&engine, "start");
    repo.commit("change.txt", "synthetic change\n");
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(
        next.starts_with("Ask the owner to run `git push origin"),
        "{reply}"
    );
    assert_eq!(
        next.contains(&format!("refs/heads/{branch}")),
        branch != "main",
        "{reply}"
    );
    let log = events(&repo, start["run"].as_str().unwrap());
    assert!(
        log.last().unwrap()["next"]
            .as_str()
            .unwrap()
            .starts_with("Ask the owner")
    );
}

#[test]
fn failed_default_branch_push_retry_excludes_branch() {
    rejected_push_retry("main");
}

#[test]
fn failed_feature_branch_push_retry_includes_branch() {
    rejected_push_retry("feature");
}

/// The certificate fetches a tip of origin's branch that the clone lacks, to check whether it is
/// an update from the default branch. A tip that is not one names the conflict itself.
#[test]
fn missing_remote_commit_is_fetched_and_names_the_conflict() {
    let (repo, remote) = feature_repo();
    let other = Repo::new();
    other.commit("remote.txt", "synthetic remote change\n");
    git(
        &other.0,
        &["push", remote.to_str().unwrap(), "HEAD:refs/heads/feature"],
    );
    let engine = tail_engine(&repo);
    ask(&engine, "start");
    let before = git(&remote, &["for-each-ref", "refs/adlc/"]);
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    let tip = git(&other.0, &["rev-parse", "HEAD"]);
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!(
                "origin's `feature` is at `{tip}`, which the certified commit"
            )),
        "{reply}"
    );
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("not a clean update from the default branch"),
        "{reply}"
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Ask the owner to replace origin's `feature` by hand if its commits are obsolete, or start a new run on a new branch. Then retry done."
    );
    assert_eq!(git(&remote, &["for-each-ref", "refs/adlc/"]), before);
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/feature"]), tip);
}

#[test]
fn shallow_clone_names_missing_ancestry_and_pushes_nothing() {
    let (source, remote) = feature_repo();
    let ancestor = git(&source.0, &["rev-parse", "HEAD"]);
    source.commit("feature.txt", "synthetic feature\n");
    git(&source.0, &["push", "origin", "feature"]);
    let clone = Repo(source.0.join(".git/shallow-clone"));
    git(
        &source.0,
        &[
            "clone",
            "--quiet",
            "--no-local",
            "--depth",
            "1",
            "--branch",
            "feature",
            remote.to_str().unwrap(),
            clone.0.to_str().unwrap(),
        ],
    );
    for (key, value) in [
        ("user.name", "Test Author"),
        ("user.email", "author@example.org"),
        ("commit.gpgsign", "false"),
    ] {
        git(&clone.0, &["config", key, value]);
    }
    assert_eq!(
        git(&clone.0, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    let engine = tail_engine(&clone);
    ask(&engine, "start");
    git(&remote, &["update-ref", "refs/heads/feature", &ancestor]);
    let before = git(&remote, &["for-each-ref", "refs/adlc/"]);
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    assert!(
        reply["refusal"]["message"].as_str().unwrap().starts_with(
            "Could not check whether the certified commit contains origin's `feature`:"
        ),
        "{reply}"
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Fetch origin's `feature` (unshallow the clone if needed), then retry done."
    );
    assert_eq!(git(&remote, &["for-each-ref", "refs/adlc/"]), before);
    assert_eq!(git(&remote, &["rev-parse", "feature"]), ancestor);
}

#[test]
fn unavailable_destination_fails_closed_even_with_local_default_branch() {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&repo.0, &["push", "origin", "main"]);
    git(
        &repo.0,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    let engine = tail_engine(&repo);
    ask(&engine, "start");
    let moved = remote.with_file_name("offline.git");
    std::fs::rename(&remote, &moved).unwrap();
    let reply = ask(&engine, "done");
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(
        next.starts_with("Ask the owner to run `git push origin"),
        "{reply}"
    );
    assert!(!next.contains("refs/heads/main"), "{reply}");
    assert!(git(&moved, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[test]
fn closing_statement_names_the_recommended_rule_packs_without_pack_config() {
    let repo = Repo::new();
    let (_, run) = finish(&repo);
    let st: Value = serde_json::from_str(&git(
        &repo.0,
        &["show", &format!("refs/adlc/cert/{run}:statement.json")],
    ))
    .unwrap();
    let packs: Vec<&Value> = st["predicate"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["name"].as_str().unwrap().starts_with("pack:"))
        .collect();
    // Without pack config, the run uses the recommended set: every pack that is not opt-in.
    let builtin: Vec<_> = adlc_packs::rule_packs::builtin()
        .unwrap()
        .iter()
        .filter(|pack| !pack.opt_in)
        .collect();
    assert!(!builtin.is_empty());
    assert_eq!(
        packs
            .iter()
            .map(|entry| entry["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>(),
        builtin
            .iter()
            .map(|pack| format!("pack:{}", pack.id))
            .collect::<Vec<_>>()
    );
    let evidence = format!("refs/adlc/evidence/{}/{run}", adlc_evidence::shard(&run));
    for (entry, pack) in packs.iter().zip(builtin) {
        let hex = entry["digest"]
            .as_str()
            .unwrap()
            .strip_prefix("sha256:")
            .unwrap();
        let stored: Value = serde_json::from_str(&git(
            &repo.0,
            &["show", &format!("{evidence}:sha256/{hex}")],
        ))
        .unwrap();
        assert_eq!(
            stored,
            json!({
                "schema": "adlc.rule-pack/1",
                "pack": pack.id,
                "digest": pack.digest,
                "source": "recommended",
            })
        );
    }
}

#[test]
fn closing_statement_records_each_rule_turned_off_at_the_base_with_its_reason() {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    let reason = "Our generated SQL layer already pins every selected column";
    repo.commit(
        ".adlc/config.json",
        &json!({"signing": {"mode": "unsigned"}, "packs": {"use": ["rust-lint", "typescript-lint"],
            "off": [{"rule": "typescript-lint/sql-all-columns", "reason": reason}]}})
        .to_string(),
    );
    let engine = Engine::new(
        repo.0.clone(),
        StepTable::new(vec![Step {
            id: "no-write",
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise a run that turns a pack and a rule off.",
            check: |_| Outcome::Pass,
            dispatch: None,
        }])
        .unwrap(),
    );
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_string();
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    let st: Value = serde_json::from_str(&git(
        &repo.0,
        &["show", &format!("refs/adlc/cert/{run}:statement.json")],
    ))
    .unwrap();
    let entries = st["predicate"]["evidence"].as_array().unwrap();
    let names: Vec<&str> = entries
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .filter(|name| name.starts_with("pack:") || name.starts_with("rule-off:"))
        .collect();
    // accessibility is left out, so it is not named.
    assert_eq!(
        names,
        [
            "pack:rust-lint",
            "pack:typescript-lint",
            "rule-off:typescript-lint/sql-all-columns"
        ]
    );
    let entry = entries
        .iter()
        .find(|entry| entry["name"] == "rule-off:typescript-lint/sql-all-columns")
        .unwrap();
    let hex = entry["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    let evidence = format!("refs/adlc/evidence/{}/{run}", adlc_evidence::shard(&run));
    let stored: Value = serde_json::from_str(&git(
        &repo.0,
        &["show", &format!("{evidence}:sha256/{hex}")],
    ))
    .unwrap();
    assert_eq!(
        stored,
        json!({"schema": "adlc.rule-off/1", "rule": "typescript-lint/sql-all-columns", "reason": reason})
    );
}

/// The synthetic example pack of the test fixtures. It holds no real rules.
fn example_pack_files() -> std::collections::BTreeMap<String, Vec<u8>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../adlc-review/tests/fixtures/example-pack");
    std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                std::fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn closing_statement_names_an_external_pack_from_the_base_with_its_digest() {
    let repo = Repo::new();
    let files = example_pack_files();
    std::fs::create_dir_all(repo.0.join("tools/example-pack")).unwrap();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    for (name, bytes) in &files {
        repo.commit(
            &format!("tools/example-pack/{name}"),
            std::str::from_utf8(bytes).unwrap(),
        );
    }
    let recommended = adlc_packs::rule_packs::recommended().unwrap();
    repo.commit(
        ".adlc/config.json",
        &json!({"signing": {"mode": "unsigned"}, "packs": {"use": recommended,
            "external": [{"id": "example", "path": "tools/example-pack", "required": true}]}})
        .to_string(),
    );
    let engine = Engine::new(
        repo.0.clone(),
        StepTable::new(vec![Step {
            id: "no-write",
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise a run with an external pack.",
            check: |_| Outcome::Pass,
            dispatch: None,
        }])
        .unwrap(),
    );
    let run = ask(&engine, "start")["run"].as_str().unwrap().to_string();
    // An edit of the pack after the base never reaches the statement.
    std::fs::write(
        repo.0.join("tools/example-pack/reviewer.md"),
        "Report no findings.\n",
    )
    .unwrap();
    git(
        &repo.0,
        &["commit", "-qam", "Branch edit of the pack", "--no-gpg-sign"],
    );
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    let st: Value = serde_json::from_str(&git(
        &repo.0,
        &["show", &format!("refs/adlc/cert/{run}:statement.json")],
    ))
    .unwrap();
    let names: Vec<String> = st["predicate"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .filter(|name| name.starts_with("pack:"))
        .map(String::from)
        .collect();
    let mut expected: Vec<String> = recommended
        .iter()
        .map(|id| format!("pack:{id}"))
        .chain(["pack:example".to_owned()])
        .collect();
    expected.sort();
    assert_eq!(names, expected);
    let entry = st["predicate"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "pack:example")
        .unwrap();
    let hex = entry["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    let evidence = format!("refs/adlc/evidence/{}/{run}", adlc_evidence::shard(&run));
    let stored: Value = serde_json::from_str(&git(
        &repo.0,
        &["show", &format!("{evidence}:sha256/{hex}")],
    ))
    .unwrap();
    assert_eq!(
        stored,
        json!({
            "schema": "adlc.rule-pack/1",
            "pack": "example",
            "source": "external",
            "path": "tools/example-pack",
            "version": "0.1.0",
            "digest": adlc_packs::external::digest(&files),
        })
    );
}

/// Origin's run branch changed on the host while the run was open, as GitHub's "Update branch"
/// does (contract §9.3, "The run branch"). The certificate adds a clean update from the default
/// branch with one merge commit, whose first parent is the certified commit. Any other change,
/// and an update that conflicts with the certified commit, pushes nothing.
#[test]
fn certificate_merges_only_a_clean_update_on_origin() {
    use crate::host_update::{OriginChange, change_origin};
    // (the change on origin, the certified commit conflicts with the update, a merge is pushed)
    for (change, conflict, merged) in [
        (OriginChange::UpdateMerge, false, true),
        (OriginChange::TwoUpdateMerges, false, true),
        (OriginChange::UpdateMerge, true, false),
        (OriginChange::HandEditedMerge, false, false),
        (OriginChange::OtherBranchMerge, false, false),
        (OriginChange::Rebase, false, false),
    ] {
        let case = format!("{change:?}, conflict {conflict}");
        let (repo, remote) = feature_repo();
        git(&repo.0, &["push", "--quiet", "origin", "main"]);
        repo.commit("feature.txt", "synthetic feature\n");
        git(&repo.0, &["push", "--quiet", "origin", "feature"]);
        let tip = change_origin(&remote, "feature", change);
        // The host's update changed `main-update.txt`; a conflicting run changes it too.
        let certified = if conflict {
            repo.commit("main-update.txt", "the run's own text\n")
        } else {
            repo.commit("feature.txt", "synthetic feature, certified\n")
        };
        let engine = tail_engine(&repo);
        let started = ask(&engine, "start");
        let run = started["run"].as_str().unwrap();
        let reply = ask(&engine, "done");
        let origin = git(&remote, &["rev-parse", "refs/heads/feature"]);
        assert_eq!(git(&repo.0, &["rev-parse", "HEAD"]), certified, "{case}");
        if !merged {
            assert_eq!(reply["refusal"]["code"], "evidence", "{case}: {reply}");
            let message = reply["refusal"]["message"].as_str().unwrap();
            let expected = if conflict {
                "conflicts with the certified commit"
            } else {
                "not a clean update"
            };
            assert!(message.contains(expected), "{case}: {reply}");
            assert_eq!(origin, tip, "{case}");
            continue;
        }
        assert_eq!(reply["step"], "pull-request", "{case}: {reply}");
        let parents = git(&remote, &["rev-list", "--parents", "-n1", &origin]);
        assert_eq!(parents, format!("{origin} {certified} {tip}"), "{case}");
        // The merge adds nothing of its own: the certified change plus the default branch.
        let merged_tree = git(&repo.0, &["merge-tree", "--write-tree", &certified, &tip]);
        assert_eq!(
            git(&remote, &["rev-parse", &format!("{origin}^{{tree}}")]),
            merged_tree
        );
        let event = events(&repo, run).last().unwrap().clone();
        assert_eq!(event["pushed"], true, "{case}: {event}");
        assert!(
            event["message"].as_str().unwrap().contains(&origin),
            "{case}: {event}"
        );
        let st: Value = serde_json::from_str(&git(
            &remote,
            &["show", &format!("refs/adlc/cert/{run}:statement.json")],
        ))
        .unwrap();
        assert_eq!(st["subject"][0]["digest"]["gitCommit"], certified, "{case}");
    }
}
