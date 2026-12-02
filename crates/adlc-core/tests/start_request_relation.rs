//! Starting on unchecked commits with a request that may describe other work.
mod support;

use adlc_conformance::core::{Serve, is_refusal};
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const SESSION: &str = "request-owner";
const QUESTION_PREFIX: &str = "existing-work-choice-";
const AMBIGUOUS: &str = "Add a payment retry";

fn question_id(packet: &Value) -> String {
    let id = packet["questions"][0]["id"].as_str().expect("question id");
    assert!(
        id.strip_prefix(QUESTION_PREFIX)
            .is_some_and(|suffix| !suffix.is_empty()),
        "{packet}"
    );
    id.to_owned()
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    head: String,
    tree: String,
    commits: String,
    status: String,
    origin_head: String,
}

struct Fixture {
    repo: PathBuf,
    serve: Option<Serve>,
    base: String,
    head: String,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let scratch = support::scratch_repo(label);
        let repo = scratch.path.clone();
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
        )
        .unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "Base"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["update-ref", "refs/remotes/origin/main", &base]);
        git(
            &repo,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&repo, &["checkout", "-b", "topic"]);
        std::fs::write(repo.join("invoices.txt"), "Synthetic invoice export\n").unwrap();
        git(&repo, &["add", "invoices.txt"]);
        git(&repo, &["commit", "-m", "Add invoice export"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);

        // Serve clears inherited provider variables. Use private settings and no
        // remote URL, so neither personal judge configuration nor a host read can
        // reach a live service.
        let personal = repo.join(".git/personal");
        std::fs::create_dir_all(&personal).unwrap();
        let settings = personal.join("settings.json");
        std::fs::write(&settings, "{}\n").unwrap();
        let empty_git_config = personal.join("gitconfig");
        std::fs::write(&empty_git_config, "").unwrap();
        let serve = Self::serve(&repo, &[]);
        Self {
            repo,
            serve: Some(serve),
            base,
            head,
            _scratch: scratch,
        }
    }

    fn serve(repo: &Path, extra: &[(&str, &str)]) -> Serve {
        let personal = repo.join(".git/personal");
        let settings = personal.join("settings.json");
        let git_config = personal.join("gitconfig");
        let mut env = vec![
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ("HOME", personal.to_str().unwrap()),
            ("USERPROFILE", personal.to_str().unwrap()),
            ("XDG_CONFIG_HOME", personal.to_str().unwrap()),
            ("GIT_CONFIG_GLOBAL", git_config.to_str().unwrap()),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GH_TOKEN", ""),
            ("GITHUB_TOKEN", ""),
        ];
        env.extend_from_slice(extra);
        Serve::start_with_env(Path::new(support::BIN), repo, &env).unwrap()
    }

    fn restart(&mut self, extra: &[(&str, &str)]) {
        drop(self.serve.take());
        self.serve = Some(Self::serve(&self.repo, extra));
    }

    fn ask_from(&mut self, session: &str, op: &str, mut extra: Value) -> Value {
        extra["id"] = json!("1");
        extra["session"] = json!(session);
        extra["op"] = json!(op);
        self.serve
            .as_mut()
            .unwrap()
            .ask(&extra.to_string(), Duration::from_secs(30))
            .unwrap()
    }

    fn ask(&mut self, op: &str, extra: Value) -> Value {
        self.ask_from(SESSION, op, extra)
    }

    fn start_ambiguous(&mut self) -> Value {
        let packet = self.ask("start", json!({"request": AMBIGUOUS}));
        assert_eq!(packet["ok"], true, "{packet}");
        assert!(packet["run"].is_null(), "{packet}");
        let questions = packet["questions"].as_array().expect("one question");
        assert_eq!(questions.len(), 1, "{packet}");
        question_id(&packet);
        assert_eq!(
            questions[0]["options"],
            json!(["These commits", "New work"])
        );
        self.assert_no_run();
        packet
    }

    fn answer(&mut self, question: &str, text: &str) -> Value {
        self.ask("answer", json!({"question": question, "text": text}))
    }

    fn assert_no_run(&self) {
        let runs = self.repo.join(".git/adlc-next/runs");
        if runs.exists() {
            assert_eq!(std::fs::read_dir(runs).unwrap().count(), 0);
        }
    }

    fn state(&self, run: &str) -> Value {
        let path = self
            .repo
            .join(".git/adlc-next/runs")
            .join(run)
            .join("state.json");
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            head: git(&self.repo, &["rev-parse", "HEAD"]),
            tree: git(&self.repo, &["rev-parse", "HEAD^{tree}"]),
            commits: git(&self.repo, &["rev-list", "--parents", "HEAD"]),
            status: git(
                &self.repo,
                &["status", "--porcelain=v1", "--untracked-files=all"],
            ),
            origin_head: git(&self.repo, &["rev-parse", "refs/remotes/origin/HEAD"]),
        }
    }

    fn assert_existing_run(&self, packet: &Value, request: &str) -> String {
        assert_eq!(packet["ok"], true, "{packet}");
        assert_eq!(packet["step"], "plan", "{packet}");
        let run = packet["run"].as_str().expect("run id").to_owned();
        let state = self.state(&run);
        assert_eq!(state["request"], request, "{state}");
        assert_eq!(state["existingWork"]["base"], self.base, "{state}");
        assert_eq!(state["existingWork"]["head"], self.head, "{state}");
        assert_eq!(state["existingWork"]["commitCount"], 1, "{state}");
        assert_eq!(
            state["existingWork"]["intent"]["source"], "request",
            "{state}"
        );
        run
    }
}

fn assert_no_relation_question(packet: &Value) {
    assert!(
        packet["questions"]
            .as_array()
            .is_none_or(|questions| questions.iter().all(|q| {
                q["id"]
                    .as_str()
                    .is_none_or(|id| !id.starts_with(QUESTION_PREFIX))
            })),
        "{packet}"
    );
}

fn system_one_response(answers: Value) -> Response {
    Response::json(
        200,
        json!({
            "id": "fixture-id",
            "model": "acme/endpoint",
            "provider": "fixture",
            "answers": answers,
            "usage": {"input_tokens": 17, "output_tokens": 3}
        }),
    )
}

fn start_with_judge(f: &mut Fixture, judge: &Stub, planning_only: bool) {
    let url = judge.url();
    let key = ["synthetic", "judge", &std::process::id().to_string()].join("-");
    let mut env = vec![
        ("ADLC_JUDGE_URL", url.as_str()),
        ("ADLC_JUDGE_API_KEY", key.as_str()),
    ];
    // The planning fixture isolates relation judging from later signal judging.
    if planning_only {
        env.push(("ADLC_NEXT_STEP_TABLE", "planning"));
    }
    f.restart(&env);
}

fn assert_relation_call(judge: &Stub, request: &str) {
    let calls = judge.requests();
    let relation_calls: Vec<_> = calls
        .iter()
        .filter_map(|call| {
            let body: Value = serde_json::from_str(&call.body).unwrap();
            (body["questions"]["related"].is_object() && body["questions"]["unrelated"].is_object())
                .then_some((call, body))
        })
        .collect();
    assert_eq!(relation_calls.len(), 1, "expected one relation judge call");
    let (call, body) = &relation_calls[0];
    assert_eq!(call.path, "/v1/systemone");
    let state = body["state"].as_str().unwrap();
    for part in [request, "Add invoice export", "invoices.txt"] {
        assert!(state.contains(part), "{part}: {state}");
    }
}

#[test]
fn system_one_related_starts_existing_work_after_one_judge_call() {
    let request = "Document the invoice export format";
    let judge = Stub::start(vec![system_one_response(json!({
        "related": {"type":"noul", "noul":0.95},
        "unrelated": {"type":"noul", "noul":0.05}
    }))]);
    let mut f = Fixture::new("relation-judge-related");
    start_with_judge(&mut f, &judge, true);

    let packet = f.ask("start", json!({"request": request}));
    f.assert_existing_run(&packet, request);
    assert_no_relation_question(&packet);
    assert_eq!(judge.requests().len(), 1);
    assert_relation_call(&judge, request);
}

#[test]
fn refused_start_removes_its_start_lock() {
    let judge = Stub::start(vec![system_one_response(json!({
        "related": {"type":"noul", "noul":0.05},
        "unrelated": {"type":"noul", "noul":0.95}
    }))]);
    let mut f = Fixture::new("relation-judge-lock");
    start_with_judge(&mut f, &judge, false);
    let packet = f.ask("start", json!({"request": "Add a payment retry"}));
    assert!(is_refusal(&packet), "{packet}");
    let dir = f.repo.join(".git/adlc-next");
    let locks: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("start-") && name.ends_with(".lock"))
        .collect();
    assert!(locks.is_empty(), "{locks:?}");
}

#[test]
fn system_one_related_also_starts_in_the_builtin_workflow() {
    let request = "Document the invoice export format";
    let judge = Stub::start(vec![
        system_one_response(json!({
            "related": {"type":"noul", "noul":0.95},
            "unrelated": {"type":"noul", "noul":0.05}
        })),
        // The built-in workflow separately judges the request's signals.
        system_one_response(json!({
            "s0": {"type":"noul", "noul":0.1},
            "s1": {"type":"noul", "noul":0.1}
        })),
    ]);
    let mut f = Fixture::new("relation-judge-builtin");
    start_with_judge(&mut f, &judge, false);

    let packet = f.ask("start", json!({"request": request}));
    f.assert_existing_run(&packet, request);
    assert_no_relation_question(&packet);
    assert_relation_call(&judge, request);
}

#[test]
fn system_one_unrelated_refuses_after_one_judge_call_without_git_changes() {
    let request = "Add a payment retry";
    let judge = Stub::start(vec![system_one_response(json!({
        "related": {"type":"noul", "noul":0.05},
        "unrelated": {"type":"noul", "noul":0.95}
    }))]);
    let mut f = Fixture::new("relation-judge-unrelated");
    start_with_judge(&mut f, &judge, false);
    let before = f.snapshot();

    let packet = f.ask("start", json!({"request": request}));
    assert!(is_refusal(&packet), "{packet}");
    assert_eq!(
        packet["refusal"]["code"], "existing-work-unrelated-request",
        "{packet}"
    );
    assert!(packet["run"].is_null(), "{packet}");
    f.assert_no_run();
    assert_eq!(f.snapshot(), before);
    assert_eq!(judge.requests().len(), 1);
    assert_relation_call(&judge, request);
}

#[test]
fn malformed_or_failed_system_one_reply_asks_the_owner() {
    let malformed = system_one_response(json!({
        "related": {"type":"noul", "noul":1.4},
        "unrelated": {"type":"noul", "noul":0.05}
    }));
    let failed = Response::text(503, "Synthetic judge unavailable".into());
    for response in [malformed, failed] {
        let judge = Stub::start(vec![response]);
        let mut f = Fixture::new("relation-judge-unclear");
        start_with_judge(&mut f, &judge, false);
        let before = f.snapshot();
        let packet = f.start_ambiguous();
        assert_eq!(f.snapshot(), before);
        assert_eq!(judge.requests().len(), 1);
        assert_relation_call(&judge, AMBIGUOUS);
        let next = f.ask("next", json!({}));
        assert_eq!(next["questions"], packet["questions"], "{next}");
        f.assert_no_run();
        assert_eq!(judge.requests().len(), 1);
    }
}

#[test]
fn explicit_these_commits_request_starts_existing_work_with_request_intent() {
    let mut f = Fixture::new("relation-explicit");
    let request = "Check these commits";
    let packet = f.ask("start", json!({"request": request}));
    let run = f.assert_existing_run(&packet, request);
    assert_no_relation_question(&packet);
    let done = f.ask("done", json!({}));
    assert_eq!(done["ok"], true, "{done}");
    assert_no_relation_question(&done);
    assert_eq!(f.state(&run)["existingWork"]["intent"]["source"], "request");
}

#[test]
fn ambiguous_request_can_select_these_commits_once() {
    let mut f = Fixture::new("relation-existing");
    let before = f.snapshot();
    let question = question_id(&f.start_ambiguous());
    assert_eq!(f.snapshot(), before);

    let packet = f.answer(&question, "These commits");
    let run = f.assert_existing_run(&packet, AMBIGUOUS);
    assert_no_relation_question(&packet);
    let next = f.ask("next", json!({}));
    assert_eq!(next["ok"], true, "{next}");
    assert_no_relation_question(&next);
    let replay = f.answer(&question, "These commits");
    assert!(is_refusal(&replay), "{replay}");
    assert_eq!(f.state(&run)["request"], AMBIGUOUS);
    assert_eq!(f.state(&run)["existingWork"]["head"], f.head);
}

#[test]
fn status_keeps_a_pending_request_question_without_starting_a_run() {
    let mut f = Fixture::new("relation-pending-status");
    let before = f.snapshot();
    let question = question_id(&f.start_ambiguous());

    let status = f.ask("status", json!({}));
    assert_eq!(
        status["refusal"]["code"], "existing-work-choice-pending",
        "{status}"
    );
    assert_eq!(
        status["refusal"]["next"],
        "Call next and answer that question before resuming a run."
    );
    assert_eq!(question_id(&f.ask("next", json!({}))), question);
    f.assert_no_run();
    assert_eq!(f.snapshot(), before);
}

#[test]
fn resumed_existing_work_keeps_start_message_for_undo() {
    let mut f = Fixture::new("relation-undo-start");
    let packet = f.ask(
        "start",
        json!({"request":AMBIGUOUS,"startMessage":"start-message","startContext":["earlier","start-message"],"startCompaction":null,"startedAt":100}),
    );
    let question = question_id(&packet);
    f.assert_no_run();
    let answer = f.answer(&question, "These commits");
    let run = f.assert_existing_run(&answer, AMBIGUOUS);
    let state = f.state(&run);
    assert_eq!(state["startMessage"], "start-message");
    assert_eq!(state["startContext"], json!(["earlier", "start-message"]));
    assert_eq!(state.get("startCompaction"), Some(&Value::Null));
    assert_eq!(state["startedAt"], 100);
    let undone = f.ask(
        "session-reverted",
        json!({"message":"start-message","event":true,"eventAt":101}),
    );
    assert_eq!(undone["stopped"], true, "{undone}");
    assert_eq!(f.state(&run)["status"], "stopped");
    let stale = f.answer(&question, "These commits");
    assert!(is_refusal(&stale), "{stale}");
}

#[test]
fn ambiguous_request_can_select_new_work_without_touching_the_branch() {
    let mut f = Fixture::new("relation-new");
    let before = f.snapshot();
    let question = question_id(&f.start_ambiguous());
    let packet = f.answer(&question, "New work");
    assert!(is_refusal(&packet), "{packet}");
    assert_eq!(
        packet["refusal"]["code"], "existing-work-unrelated-request",
        "{packet}"
    );
    let next = packet["refusal"]["next"].as_str().unwrap().to_lowercase();
    assert!(next.contains("worktree"), "{packet}");
    assert!(
        next.contains("origin") && next.contains("default"),
        "{packet}"
    );
    assert!(packet["run"].is_null(), "{packet}");
    f.assert_no_run();
    assert_eq!(f.snapshot(), before);

    let replay = f.answer(&question, "These commits");
    assert!(is_refusal(&replay), "{replay}");
    f.assert_no_run();
    assert_eq!(f.snapshot(), before);
}

#[test]
fn failed_start_keeps_the_answer_available_for_retry() {
    let mut f = Fixture::new("relation-retry-start");
    let question = question_id(&f.start_ambiguous());
    let runs = f.repo.join(".git/adlc-next/runs");
    std::fs::write(&runs, "not a directory").unwrap();
    let refused = f.answer(&question, "These commits");
    assert!(is_refusal(&refused), "{refused}");
    std::fs::remove_file(runs).unwrap();
    let pending = f.ask("next", json!({}));
    assert_eq!(question_id(&pending), question);
    let started = f.answer(&question, "These commits");
    f.assert_existing_run(&started, AMBIGUOUS);
}

#[test]
fn delayed_answer_cannot_settle_a_later_question() {
    let mut f = Fixture::new("relation-delayed-answer");
    let before = f.snapshot();
    let first = question_id(&f.start_ambiguous());
    let declined = f.answer(&first, "New work");
    assert_eq!(
        declined["refusal"]["code"], "existing-work-unrelated-request",
        "{declined}"
    );
    f.assert_no_run();

    let second_packet = f.start_ambiguous();
    let second = question_id(&second_packet);
    assert_ne!(first, second, "{second_packet}");
    for text in ["These commits", "New work"] {
        let delayed = f.answer(&first, text);
        assert!(is_refusal(&delayed), "{delayed}");
        assert_eq!(delayed["refusal"]["code"], "unknown-question", "{delayed}");
        f.assert_no_run();
        assert_eq!(f.snapshot(), before);
        let current = f.ask("next", json!({}));
        assert_eq!(current["ok"], true, "{current}");
        assert_eq!(
            current["questions"], second_packet["questions"],
            "{current}"
        );
    }

    let started = f.answer(&second, "These commits");
    f.assert_existing_run(&started, AMBIGUOUS);
    assert_no_relation_question(&started);
}

#[test]
fn wrong_session_and_invalid_answer_cannot_consume_the_question() {
    let mut f = Fixture::new("relation-invalid");
    let before = f.snapshot();
    let question = question_id(&f.start_ambiguous());
    let wrong_session = f.ask_from(
        "different-session",
        "answer",
        json!({"question": &question, "text": "These commits"}),
    );
    assert!(is_refusal(&wrong_session), "{wrong_session}");
    f.assert_no_run();
    for text in ["", "both", "something else"] {
        let invalid = f.answer(&question, text);
        assert!(is_refusal(&invalid), "{invalid}");
        f.assert_no_run();
    }
    assert_eq!(f.snapshot(), before);
    let packet = f.answer(&question, "These commits");
    f.assert_existing_run(&packet, AMBIGUOUS);
    assert_no_relation_question(&packet);
}

#[test]
fn answer_cannot_adopt_a_changed_head() {
    let mut f = Fixture::new("relation-head-moved");
    let question = question_id(&f.start_ambiguous());
    std::fs::write(f.repo.join("later.txt"), "A later synthetic change\n").unwrap();
    git(&f.repo, &["add", "later.txt"]);
    git(&f.repo, &["commit", "-m", "Later change"]);
    let moved = f.snapshot();
    assert_ne!(moved.head, f.head);

    let packet = f.answer(&question, "These commits");
    assert!(is_refusal(&packet), "{packet}");
    assert!(packet["run"].is_null(), "{packet}");
    f.assert_no_run();
    assert_eq!(f.snapshot(), moved);
}

#[test]
fn a_new_start_replaces_a_stale_question_without_reusing_its_answer() {
    let mut f = Fixture::new("relation-stale-restart");
    let old = question_id(&f.start_ambiguous());
    std::fs::write(f.repo.join("later.txt"), "A later synthetic change\n").unwrap();
    git(&f.repo, &["add", "later.txt"]);
    git(&f.repo, &["commit", "-m", "Later change"]);
    let new = question_id(&f.start_ambiguous());
    assert_ne!(old, new);
    let replay = f.answer(&old, "These commits");
    assert_eq!(replay["refusal"]["code"], "unknown-question", "{replay}");
    f.assert_no_run();
    let refused = f.answer(&new, "New work");
    assert_eq!(
        refused["refusal"]["code"], "existing-work-unrelated-request",
        "{refused}"
    );
}

#[test]
fn answer_cannot_use_a_stale_base_snapshot() {
    let mut f = Fixture::new("relation-base-moved");
    let question = question_id(&f.start_ambiguous());
    git(
        &f.repo,
        &["update-ref", "refs/remotes/origin/main", &f.head],
    );
    let moved = f.snapshot();
    assert_ne!(moved.origin_head, f.base);

    let packet = f.answer(&question, "These commits");
    assert!(is_refusal(&packet), "{packet}");
    assert!(packet["run"].is_null(), "{packet}");
    f.assert_no_run();
    assert_eq!(f.snapshot(), moved);
}

#[test]
fn pending_next_survives_a_serve_restart_without_calling_the_judge_again() {
    let mut f = Fixture::new("relation-pending-restart");
    let judge = Stub::start(vec![Response::json(
        200,
        json!({
            "id": "fixture-id",
            "model": "acme/endpoint",
            "provider": "fixture",
            "answers": {
                "related": {"type": "noul", "noul": 0.5},
                "unrelated": {"type": "noul", "noul": 0.5}
            },
            "usage": {"input_tokens": 17, "output_tokens": 3}
        }),
    )]);
    let url = judge.url();
    let key = ["synthetic", "judge", &std::process::id().to_string()].join("-");
    let env = [
        ("ADLC_JUDGE_URL", url.as_str()),
        ("ADLC_JUDGE_API_KEY", key.as_str()),
    ];
    f.restart(&env);
    let before = f.snapshot();
    let first = f.start_ambiguous();
    let question = question_id(&first);
    assert_eq!(judge.requests().len(), 1);

    let repeated = f.ask("start", json!({"request": AMBIGUOUS}));
    assert_eq!(repeated["questions"], first["questions"], "{repeated}");
    assert_eq!(judge.requests().len(), 1);

    let next = f.ask("next", json!({}));
    assert_eq!(next["ok"], true, "{next}");
    assert_eq!(next["questions"], first["questions"], "{next}");
    assert_eq!(next["request"], first["request"], "{next}");
    assert_eq!(next["existingWork"], first["existingWork"], "{next}");
    f.assert_no_run();
    assert_eq!(judge.requests().len(), 1);

    f.restart(&env);
    let resumed = f.ask("next", json!({}));
    assert_eq!(resumed["ok"], true, "{resumed}");
    assert_eq!(resumed["questions"], first["questions"], "{resumed}");
    assert_eq!(resumed["request"], first["request"], "{resumed}");
    assert_eq!(resumed["existingWork"], first["existingWork"], "{resumed}");
    f.assert_no_run();
    assert_eq!(judge.requests().len(), 1);

    let declined = f.answer(&question, "New work");
    assert_eq!(
        declined["refusal"]["code"], "existing-work-unrelated-request",
        "{declined}"
    );
    f.assert_no_run();
    assert_eq!(f.snapshot(), before);
    assert_eq!(judge.requests().len(), 1);
}

#[test]
fn ignored_run_documents_are_not_repaired_for_ambiguous_or_unrelated_work() {
    for request in [AMBIGUOUS, "New unrelated work"] {
        let mut f = Fixture::new("relation-ignore-repair");
        let ignore = ".adlc/*\n";
        std::fs::write(f.repo.join(".gitignore"), ignore).unwrap();
        git(&f.repo, &["add", ".gitignore"]);
        git(&f.repo, &["commit", "-m", "Ignore run documents"]);
        assert_eq!(
            git(
                &f.repo,
                &["check-ignore", ".adlc/changes/probe/ticket.json"]
            ),
            ".adlc/changes/probe/ticket.json"
        );
        let before = f.snapshot();
        let packet = f.ask("start", json!({"request": request}));
        if request == AMBIGUOUS {
            assert_eq!(packet["ok"], true, "{packet}");
            let question = question_id(&packet);
            assert!(packet["run"].is_null(), "{packet}");
            f.assert_no_run();
            assert_eq!(f.snapshot(), before);
            assert_eq!(
                std::fs::read_to_string(f.repo.join(".gitignore")).unwrap(),
                ignore
            );
            let declined = f.answer(&question, "New work");
            assert_eq!(
                declined["refusal"]["code"], "existing-work-unrelated-request",
                "{declined}"
            );
        } else {
            assert_eq!(
                packet["refusal"]["code"], "existing-work-unrelated-request",
                "{packet}"
            );
        }
        f.assert_no_run();
        assert_eq!(f.snapshot(), before);
        assert_eq!(
            std::fs::read_to_string(f.repo.join(".gitignore")).unwrap(),
            ignore
        );
    }
}

#[test]
fn changing_branch_while_the_question_is_pending_never_starts_a_run() {
    for choice in ["These commits", "New work"] {
        let mut f = Fixture::new("relation-branch-moved");
        let question = question_id(&f.start_ambiguous());
        git(&f.repo, &["checkout", "-b", "other"]);
        let moved = f.snapshot();
        assert_eq!(moved.head, f.head);
        let packet = f.answer(&question, choice);
        assert!(is_refusal(&packet), "{packet}");
        assert!(packet["run"].is_null(), "{packet}");
        f.assert_no_run();
        assert_eq!(f.snapshot(), moved);
        assert_eq!(git(&f.repo, &["branch", "--show-current"]), "other");
    }
}

#[test]
fn a_dirty_tree_while_the_question_is_pending_never_starts_a_run() {
    for choice in ["These commits", "New work"] {
        let mut f = Fixture::new("relation-dirty");
        let question = question_id(&f.start_ambiguous());
        let content = "Uncommitted synthetic change\n";
        std::fs::write(f.repo.join("invoices.txt"), content).unwrap();
        std::fs::write(f.repo.join("local.txt"), "Untracked synthetic note\n").unwrap();
        let dirty = f.snapshot();
        assert!(!dirty.status.is_empty());
        let packet = f.answer(&question, choice);
        assert!(is_refusal(&packet), "{packet}");
        assert!(packet["run"].is_null(), "{packet}");
        f.assert_no_run();
        assert_eq!(f.snapshot(), dirty);
        assert_eq!(
            std::fs::read_to_string(f.repo.join("invoices.txt")).unwrap(),
            content
        );
        assert_eq!(
            std::fs::read_to_string(f.repo.join("local.txt")).unwrap(),
            "Untracked synthetic note\n"
        );
    }
}

fn concurrent_starts_wait_for_judge(
    label: &str,
    second_session: &'static str,
    second_request: &'static str,
) {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{Ipv4Addr, TcpListener},
        sync::mpsc,
        thread,
    };

    fn assert_no_pending_questions(dir: &Path) {
        if !dir.exists() {
            return;
        }
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            assert_ne!(entry.file_name(), "pending.json", "{:?}", entry.path());
            if entry.file_type().unwrap().is_dir() {
                assert_no_pending_questions(&entry.path());
            }
        }
    }

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (arrived_tx, arrived_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request_line = line.trim().to_owned();
        let mut length = None;
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
        let mut bytes = vec![0; length.expect("Content-Length")];
        reader.read_exact(&mut bytes).unwrap();
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        arrived_tx.send((request_line, request)).unwrap();
        if release_rx.recv_timeout(Duration::from_secs(90)).is_err() {
            return;
        }
        let body = json!({
            "id":"fixture-id", "model":"acme/endpoint", "provider":"fixture",
            "answers": {
                "related":{"type":"noul","noul":0.95},
                "unrelated":{"type":"noul","noul":0.05}
            },
            "usage":{"input_tokens":17,"output_tokens":3}
        })
        .to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        ).unwrap();
    });

    let mut f = Fixture::new(label);
    // This fixed table avoids a separate signal judge after the relation judge.
    f.restart(&[("ADLC_NEXT_STEP_TABLE", "planning")]);
    let key = ["synthetic", "judge", &std::process::id().to_string()].join("-");
    let mut first = Fixture::serve(
        &f.repo,
        &[
            ("ADLC_NEXT_STEP_TABLE", "planning"),
            ("ADLC_JUDGE_URL", &url),
            ("ADLC_JUDGE_API_KEY", &key),
        ],
    );
    let request = "Document the invoice export format";
    let worker = thread::spawn(move || {
        first
            .ask(
                &json!({"id":"first", "session":"first-session", "op":"start", "request":request})
                    .to_string(),
                Duration::from_secs(120),
            )
            .unwrap()
    });

    let (line, sent) = arrived_rx.recv_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!(line, "POST /v1/systemone HTTP/1.1");
    assert!(sent["questions"]["related"].is_object(), "{sent}");
    assert!(sent["questions"]["unrelated"].is_object(), "{sent}");
    f.assert_no_run();
    let mut second_serve = Fixture::serve(&f.repo, &[("ADLC_NEXT_STEP_TABLE", "planning")]);
    let (ready_tx, ready_rx) = mpsc::channel();
    let (second_tx, second_rx) = mpsc::channel();
    let second_worker = thread::spawn(move || {
        ready_tx.send(()).unwrap();
        let reply = second_serve.ask(
            &json!({"id":"second", "session":second_session, "op":"start", "request":second_request})
                .to_string(),
            Duration::from_secs(120),
        );
        second_tx.send(reply).unwrap();
    });
    ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let early = second_rx.recv_timeout(Duration::from_secs(1));
    f.assert_no_run();
    assert_no_pending_questions(&f.repo.join(".git/adlc-next/existing-work-pending"));

    release_tx.send(()).unwrap();
    server.join().unwrap();
    let started = worker.join().unwrap();
    let second = match early {
        Ok(reply) => panic!("competing start finished while the judge was blocked: {reply:?}"),
        Err(mpsc::RecvTimeoutError::Timeout) => second_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("competing start did not finish after the judge was released")
            .unwrap(),
        Err(error) => panic!("competing start failed while the judge was blocked: {error}"),
    };
    second_worker.join().unwrap();

    let run = f.assert_existing_run(&started, request);
    assert_eq!(f.state(&run)["session"], "first-session");
    assert!(is_refusal(&second), "{second}");
    assert_eq!(second["refusal"]["code"], "run-open", "{second}");
    assert_no_relation_question(&second);
    assert_no_pending_questions(&f.repo.join(".git/adlc-next/existing-work-pending"));
    let runs = f.repo.join(".git/adlc-next/runs");
    assert_eq!(std::fs::read_dir(&runs).unwrap().count(), 1);

    if second_session == "first-session" {
        let next = f.ask_from(second_session, "next", json!({}));
        assert_eq!(next["ok"], true, "{next}");
        assert_eq!(next["run"], run, "{next}");
        assert_no_relation_question(&next);
        assert_eq!(f.state(&run)["session"], "first-session");

        // Even a different request from the holder must not create a resume block.
        let different = f.ask_from(
            second_session,
            "start",
            json!({"request":"Check these commits"}),
        );
        assert!(is_refusal(&different), "{different}");
        assert_eq!(different["refusal"]["code"], "run-open", "{different}");
        for fields in [json!({}), json!({"run": &run})] {
            let next = f.ask_from(second_session, "next", fields);
            assert_eq!(next["ok"], true, "{next}");
            assert_eq!(next["run"], run, "{next}");
            assert_no_relation_question(&next);
            assert_eq!(f.state(&run)["session"], "first-session");
        }
    } else {
        let next_action = second["refusal"]["next"].as_str().unwrap();
        assert!(next_action.contains("confirm"), "{second}");
        assert!(next_action.contains(&run), "{second}");
        let original = f.state(&run);
        let common = adlc_core::git::discover(&f.repo).unwrap().common_dir;
        adlc_core::state::record_parent(&common, "competing-child", second_session).unwrap();
        for session in [second_session, "competing-child"] {
            for fields in [json!({}), json!({"run": &run})] {
                let reply = f.ask_from(session, "next", fields);
                assert!(is_refusal(&reply), "{session}: {reply}");
                assert_eq!(
                    reply["refusal"]["code"], "resume-confirmation-required",
                    "{session}: {reply}"
                );
                assert_no_relation_question(&reply);
                assert_eq!(f.state(&run), original, "{session}: {reply}");
            }
        }
    }
    assert_no_pending_questions(&f.repo.join(".git/adlc-next/existing-work-pending"));
    assert_eq!(std::fs::read_dir(runs).unwrap().count(), 1);
}

#[test]
fn concurrent_starts_on_one_branch_wait_while_the_judge_is_blocked() {
    concurrent_starts_wait_for_judge(
        "relation-start-lock",
        "second-session",
        "Check these commits",
    );
}

#[test]
fn concurrent_duplicate_start_does_not_block_the_winning_session() {
    concurrent_starts_wait_for_judge(
        "relation-start-lock-same-session",
        "first-session",
        "Document the invoice export format",
    );
}

#[test]
fn children_of_a_pending_session_cannot_adopt_another_run() {
    let mut f = Fixture::new("relation-child-pending");
    let question = question_id(&f.start_ambiguous());
    let common = adlc_core::git::discover(&f.repo).unwrap().common_dir;
    adlc_core::state::record_parent(&common, "child", SESSION).unwrap();
    adlc_core::state::record_parent(&common, "grandchild", "child").unwrap();
    let child_answer = f.ask_from(
        "child",
        "answer",
        json!({"question": question, "text": "These commits"}),
    );
    assert!(is_refusal(&child_answer), "{child_answer}");
    let opened = f.ask_from(
        "another-session",
        "start",
        json!({"request":"Check these commits"}),
    );
    let run = f.assert_existing_run(&opened, "Check these commits");
    let before = f.state(&run);
    for session in ["child", "grandchild"] {
        for op in ["next", "done", "answer", "approve", "status", "why"] {
            let reply = f.ask_from(session, op, json!({"run":run}));
            assert!(is_refusal(&reply), "{session} {op}: {reply}");
        }
    }
    assert_eq!(f.state(&run), before);
    f.restart(&[]);
    let reply = f.ask_from("grandchild", "next", json!({"run":run}));
    assert!(is_refusal(&reply), "{reply}");
    assert_eq!(f.state(&run), before);
}

#[test]
fn a_pending_parent_does_not_block_a_childs_explicit_independent_run() {
    let mut f = Fixture::new("relation-independent-holder");
    let worktree = adlc_conformance::target_scratch!("independent-worktree");
    let sibling = worktree.path.clone();
    git(
        &f.repo,
        &[
            "worktree",
            "add",
            "-b",
            "independent",
            sibling.to_str().unwrap(),
            "refs/remotes/origin/main",
        ],
    );
    let mut other = Serve::start_with_env(Path::new(support::BIN), &sibling, &[]).unwrap();
    let start = json!({"id":"1", "session":"child", "op":"start", "request":"Update the independent guide"});
    let opened = other
        .ask(&start.to_string(), Duration::from_secs(30))
        .unwrap();
    assert_eq!(opened["ok"], true, "{opened}");
    let run = opened["run"].as_str().unwrap().to_owned();
    let common = adlc_core::git::discover(&f.repo).unwrap().common_dir;
    adlc_core::state::record_parent(&common, "child", SESSION).unwrap();
    let question = f.ask("start", json!({"request": AMBIGUOUS}));
    assert!(
        question["questions"][0]["id"]
            .as_str()
            .is_some_and(|id| id.starts_with(QUESTION_PREFIX)),
        "{question}"
    );
    let reply = f.ask_from("child", "next", json!({"run":run}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["run"], run);
}

#[test]
fn a_moved_run_cannot_turn_a_pending_start_into_a_resume() {
    let mut f = Fixture::new("relation-run-open-moved");
    let question = question_id(&f.start_ambiguous());
    let opened = f.ask_from(
        "another-session",
        "start",
        json!({"request": "Check these commits"}),
    );
    let run = f.assert_existing_run(&opened, "Check these commits");
    let original = f.state(&run);
    std::fs::write(f.repo.join("plan.txt"), "Synthetic planning note\n").unwrap();
    git(&f.repo, &["add", "plan.txt"]);
    git(&f.repo, &["commit", "-m", "Add planning note"]);
    for (op, fields) in [
        ("next", json!({})),
        ("start", json!({"request": AMBIGUOUS})),
        (
            "answer",
            json!({"question": question, "text": "These commits"}),
        ),
        ("next", json!({})),
    ] {
        let reply = f.ask(op, fields);
        assert_eq!(
            reply["refusal"]["code"], "existing-work-choice-run-open",
            "{reply}"
        );
    }
    assert_eq!(f.state(&run), original);
}

#[test]
fn choosing_these_commits_cannot_bypass_an_independently_opened_run() {
    let mut f = Fixture::new("relation-run-open");
    let question = question_id(&f.start_ambiguous());
    let opened = f.ask_from(
        "another-session",
        "start",
        json!({"request": "Check these commits"}),
    );
    let run = f.assert_existing_run(&opened, "Check these commits");
    let original = f.state(&run);
    assert_eq!(original["session"], "another-session");
    let before = f.snapshot();

    let packet = f.answer(&question, "These commits");
    assert!(is_refusal(&packet), "{packet}");
    assert_eq!(packet["refusal"]["code"], "existing-work-choice-run-open");
    assert_eq!(f.state(&run), original);
    for op in ["next", "done", "approve", "status", "why"] {
        let reply = f.ask(op, json!({}));
        assert_eq!(
            reply["refusal"]["code"], "existing-work-choice-run-open",
            "{reply}"
        );
        assert_eq!(f.state(&run), original, "{op}: {reply}");
    }
    // Even an explicit run ID must not turn this session into the run holder.
    for (op, extra) in [
        ("next", json!({"run":&run})),
        ("done", json!({"run":&run})),
        ("status", json!({"run":&run})),
        ("why", json!({"run":&run,"step":"plan"})),
        (
            "answer",
            json!({"run":&run,"question":&question,"text":"New work"}),
        ),
    ] {
        let reply = f.ask(op, extra);
        assert!(is_refusal(&reply), "{reply}");
        assert_eq!(
            reply["refusal"]["code"], "existing-work-choice-run-open",
            "{reply}"
        );
        assert_eq!(f.state(&run), original, "{op}: {reply}");
    }
    let runs = f.repo.join(".git/adlc-next/runs");
    assert_eq!(std::fs::read_dir(runs).unwrap().count(), 1);
    assert_eq!(f.state(&run), original);
    assert_eq!(f.snapshot(), before);
}
