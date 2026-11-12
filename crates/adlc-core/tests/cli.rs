//! The command line, one process per call.

mod support;

use serde_json::Value;
use std::path::Path;
use std::process::Command;
use support::{BIN, scratch_repo};

/// Runs `adlc-next args` in `repo`; returns the exit code and the parsed reply.
fn run(repo: &Path, args: &[&str]) -> (i32, Value) {
    let out = Command::new(BIN)
        .args(args)
        .current_dir(repo)
        .output()
        .expect("cannot run adlc-next");
    let code = out.status.code().expect("exit code");
    let text = String::from_utf8_lossy(&out.stdout);
    let reply = serde_json::from_str(text.trim()).unwrap_or(Value::Null);
    (code, reply)
}

#[test]
fn cli_verbs_round_trip() {
    let repo = scratch_repo("cli-round-trip");

    let (code, started) = run(&repo, &["start", "Keep", "line", "breaks"]);
    assert_eq!(code, 0, "{started}");
    assert_eq!(started["step"], "stub-one");
    assert_eq!(started["position"], serde_json::json!([1, 3]));
    let run_id = started["run"].as_str().unwrap().to_string();

    let (code, next) = run(&repo, &["next"]);
    assert_eq!(code, 0, "{next}");
    assert_eq!(next["run"], run_id.as_str());

    let (code, refused) = run(&repo, &["done"]);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["refusal"]["code"], "not-ready");

    let note = repo.join(format!(".adlc/changes/{run_id}/stub-one.md"));
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    std::fs::write(&note, "done\n").unwrap();
    let (code, advanced) = run(&repo, &["done", "--step", "stub-one"]);
    assert_eq!(code, 0, "{advanced}");
    assert_eq!(advanced["step"], "stub-two");

    let (code, status) = run(&repo, &["--session", "cli-2", "status"]);
    assert_eq!(code, 0, "{status}");
    assert_eq!(status["session"], "cli-2");
    assert_eq!(status["step"], "stub-two");

    let (code, why) = run(&repo, &["why"]);
    assert_eq!(code, 0, "{why}");
    assert!(why["why"].as_str().is_some_and(|s| !s.is_empty()));
    let (code, why) = run(&repo, &["why", "stub-one"]);
    assert_eq!(code, 0, "{why}");
    assert_eq!(why["step"], "stub-one");
    let (code, refused) = run(&repo, &["why", "nope"]);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["refusal"]["code"], "unknown-step");

    let (code, refused) = run(&repo, &["--run", &run_id, "answer", "nope", "some", "text"]);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["refusal"]["code"], "unknown-question");
}

#[test]
fn usage_errors_exit_2() {
    let repo = scratch_repo("cli-usage");
    for args in [&[][..], &["frobnicate"], &["start"], &["answer", "q"]] {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).trim().is_empty(),
            "usage errors say what to do: {args:?}"
        );
    }
}
