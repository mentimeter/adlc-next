//! A person can stop an open run without advancing or certifying it.
mod support;

use adlc_core::{
    engine::Engine,
    git,
    state::{self, Question, RunStatus, WaitingFor},
    steps,
    stop::{self, Confirm},
};
use serde_json::{Value, json};
use std::path::Path;

struct Choice(bool);
impl Confirm for Choice {
    fn confirm(&mut self, text: &str) -> bool {
        for label in ["Run:", "Branch:", "Request:", "Step:", "waitingFor:"] {
            assert!(text.contains(label), "{text}");
        }
        self.0
    }
}

fn ask(engine: &Engine, op: &str, extra: Value) -> Value {
    let mut request = json!({"session":"holder", "op":op});
    for (key, value) in extra.as_object().unwrap() {
        request[key] = value.clone();
    }
    support::handle(engine, &request)
}

fn setup(label: &str) -> (std::path::PathBuf, Engine, String) {
    let path = support::scratch_repo(label);
    let engine = Engine::new(path.clone(), steps::stubs());
    let reply = ask(&engine, "start", json!({"request":"Add a synthetic note"}));
    assert_eq!(reply["ok"], true, "{reply}");
    (path, engine, reply["run"].as_str().unwrap().into())
}

fn guarded(engine: &Engine, session: &str, parent: Option<&str>) -> bool {
    let reply = support::handle(
        engine,
        &json!({"session":session,"parentSession":parent,"op":"tool-before","tool":"write","args":{"filePath":"src/lib.rs","content":"note"}}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    reply["decision"] == "deny"
}

fn git(path: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn stops_preserves_progress_and_waiting_clears_questions_and_logs() {
    let (path, _, run) = setup("stop-state");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let mut before = state::load(&repo.common_dir, &run).unwrap();
    before.waiting_for = WaitingFor::Owner;
    before.questions.push(Question {
        id: "handover-stub-one".into(),
        text: "Retry?".into(),
        options: vec!["retry".into(), "stop".into()],
    });
    state::save_atomic(&dir, &before).unwrap();
    let reply = stop::stop(&repo, None, &mut Choice(true)).unwrap();
    assert_eq!(
        reply,
        json!({"ok":true,"run":run,"status":"stopped","step":"stub-one","sessions":["holder"]})
    );
    let mut expected = before;
    expected.status = RunStatus::Stopped;
    expected.questions.clear();
    assert_eq!(state::load(&repo.common_dir, &run).unwrap(), expected);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let entry: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert!(entry["ts"].is_number());
    assert_eq!(
        entry["request"],
        json!({"op":"stop","session":"cli","run":run,"source":"terminal"})
    );
    assert_eq!(entry["reply"], reply);
}

#[test]
fn releases_holder_ancestors_and_subagents_but_not_another_runs_guard() {
    let (path, engine, run) = setup("stop-guard");
    let repo = git::discover(&path).unwrap();
    state::record_parent(&repo.common_dir, "holder", "root").unwrap();
    for (session, parent) in [
        ("holder", None),
        ("root", None),
        ("child", Some("holder")),
        ("sibling", Some("root")),
    ] {
        assert!(guarded(&engine, session, parent), "{session}");
    }
    stop::stop(&repo, Some(&run), &mut Choice(true)).unwrap();
    for session in ["holder", "root", "child", "sibling"] {
        assert!(!guarded(&engine, session, None), "{session}");
    }

    let next = ask(&engine, "start", json!({"request":"Another note"}));
    assert_eq!(next["ok"], true, "{next}");
    let second = next["run"].as_str().unwrap();
    let mut first = state::load(&repo.common_dir, &run).unwrap();
    first.status = RunStatus::Open;
    state::save_atomic(&state::run_dir(&repo.common_dir, &run), &first).unwrap();
    stop::stop(&repo, Some(second), &mut Choice(true)).unwrap();
    assert!(guarded(&engine, "holder", None));
    assert!(guarded(&engine, "child", None));
}

#[test]
fn refuses_finished_and_stopped_without_confirmation() {
    struct Never;
    impl Confirm for Never {
        fn confirm(&mut self, _: &str) -> bool {
            panic!("closed run must not prompt")
        }
    }
    let (path, _, run) = setup("stop-closed");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    for (status, code) in [
        (RunStatus::Finished, "run-finished"),
        (RunStatus::Stopped, "run-stopped"),
    ] {
        let mut st = state::load(&repo.common_dir, &run).unwrap();
        st.status = status;
        state::save_atomic(&dir, &st).unwrap();
        let error = stop::stop(&repo, Some(&run), &mut Never).unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(error.next, "Call start <request> to begin a new run.");
        assert_eq!(state::load(&repo.common_dir, &run).unwrap(), st);
    }
}

#[test]
fn resolves_this_branch_or_explicit_id_from_another_worktree() {
    let (path, _, run) = setup("stop-worktree");
    git(&path, &["commit", "--allow-empty", "-qm", "Synthetic base"]);
    let other = path.join("other-worktree");
    git(
        &path,
        &["worktree", "add", "-qb", "other", other.to_str().unwrap()],
    );
    let repo = git::discover(&other).unwrap();
    assert_eq!(
        stop::stop(&repo, None, &mut Choice(true)).unwrap_err().code,
        "no-run"
    );
    git(&other, &["checkout", "--detach", "--quiet"]);
    let repo = git::discover(&other).unwrap();
    assert_eq!(
        stop::stop(&repo, None, &mut Choice(true)).unwrap_err().code,
        "no-run"
    );
    assert_eq!(
        stop::stop(&repo, Some(&run), &mut Choice(true)).unwrap()["run"],
        run
    );
}

#[test]
fn cancellation_changes_neither_state_nor_log() {
    let (path, _, run) = setup("stop-cancel");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let before = std::fs::read(dir.join("state.json")).unwrap();
    let log = std::fs::read(dir.join("log.jsonl")).unwrap();
    let error = stop::stop(&repo, None, &mut Choice(false)).unwrap_err();
    assert_eq!(error.code, "stop-cancelled");
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
    assert_eq!(std::fs::read(dir.join("log.jsonl")).unwrap(), log);
}

#[test]
fn busy_run_refuses_with_stop_next_action() {
    let (path, _, run) = setup("stop-busy");
    let repo = git::discover(&path).unwrap();
    let _lock = state::lock(&state::run_dir(&repo.common_dir, &run)).unwrap();
    let error = stop::stop(&repo, None, &mut Choice(true)).unwrap_err();
    assert_eq!(error.code, "run-busy");
    assert_eq!(
        error.next,
        "Wait for the running operation to finish, then run adlc-next stop again."
    );
    assert_eq!(
        state::load(&repo.common_dir, &run).unwrap().status,
        RunStatus::Open
    );
}

#[test]
fn reloads_after_confirmation_before_stopping() {
    let (path, _, run) = setup("stop-reload");
    let repo = git::discover(&path).unwrap();
    struct Finish<'a>(&'a git::Repo, &'a str);
    impl Confirm for Finish<'_> {
        fn confirm(&mut self, _: &str) -> bool {
            let mut st = state::load(&self.0.common_dir, self.1).unwrap();
            st.status = RunStatus::Finished;
            state::save_atomic(&state::run_dir(&self.0.common_dir, self.1), &st).unwrap();
            true
        }
    }
    let error = stop::stop(&repo, Some(&run), &mut Finish(&repo, &run)).unwrap_err();
    assert_eq!(error.code, "run-finished");
}

#[test]
fn stopped_run_cannot_finish_or_answer_and_start_begins_again() {
    let (path, engine, run) = setup("stop-lifecycle");
    let repo = git::discover(&path).unwrap();
    let dir = state::run_dir(&repo.common_dir, &run);
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.questions.push(Question {
        id: "handover-stub-one".into(),
        text: "Retry?".into(),
        options: vec!["retry".into(), "stop".into()],
    });
    state::save_atomic(&dir, &st).unwrap();
    stop::stop(&repo, None, &mut Choice(true)).unwrap();
    assert_eq!(
        ask(&engine, "done", json!({"run":run}))["refusal"]["code"],
        "run-stopped"
    );
    assert_eq!(
        ask(
            &engine,
            "answer",
            json!({"run":run,"question":"handover-stub-one","text":"retry"})
        )["refusal"]["code"],
        "unknown-question"
    );
    let refs = std::process::Command::new("git")
        .args(["for-each-ref", "refs/adlc/cert/"])
        .current_dir(&path)
        .output()
        .unwrap();
    assert!(refs.status.success());
    assert!(refs.stdout.is_empty());
    let started = ask(&engine, "start", json!({"request":"Begin again"}));
    assert_eq!(started["ok"], true, "{started}");
    assert_ne!(started["run"], run);
    assert_eq!(started["step"], "stub-one");
}

#[test]
fn validates_explicit_ids() {
    let (path, _, _) = setup("stop-id");
    let repo = git::discover(&path).unwrap();
    for (id, code) in [
        ("../outside", "bad-request"),
        ("T-00000000000000000000000000", "unknown-run"),
    ] {
        assert_eq!(
            stop::stop(&repo, Some(id), &mut Choice(true))
                .unwrap_err()
                .code,
            code
        );
    }
}
