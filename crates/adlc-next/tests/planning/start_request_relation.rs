//! Starting on unchecked commits with a request that may describe other work.
use crate::support;

use adlc_conformance::core::{Serve, is_refusal};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const SESSION: &str = "request-owner";
const QUESTION_PREFIX: &str = "retroactive-choice-";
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

use support::git;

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
        assert_eq!(state["retroactive"]["base"], self.base, "{state}");
        assert_eq!(state["retroactive"]["head"], self.head, "{state}");
        assert_eq!(state["retroactive"]["commitCount"], 1, "{state}");
        assert_eq!(
            state["retroactive"]["intent"]["source"], "request",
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

/// The packet id of a relation `judge-dispatch` refusal. The packet holds the request, the commit
/// subjects and the changed paths, as data.
fn relation_packet(reply: &Value, request: &str) -> String {
    assert_eq!(reply["refusal"]["code"], "judge-dispatch", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("retroactive relation"),
        "{reply}"
    );
    let dispatch = &reply["refusal"]["dispatch"];
    assert_eq!(dispatch["role"], "judge", "{reply}");
    assert_eq!(
        dispatch["title"], "P0 Triage · Check branch commits",
        "{reply}"
    );
    let path = dispatch["brief"]
        .as_str()
        .unwrap()
        .split_once("Read the file ")
        .and_then(|(_, rest)| rest.split_once(" and follow it."))
        .map(|(path, _)| PathBuf::from(path))
        .expect("the brief names the packet file");
    let text = std::fs::read_to_string(&path).unwrap();
    for part in [request, "Add invoice export", "invoices.txt", "unrelated"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    path.file_stem().unwrap().to_str().unwrap().to_owned()
}

/// A start through the harness relation judge: the first start asks for the dispatch, and the
/// second passes `reply` under the packet id, or no reply.
fn judged_start(f: &mut Fixture, request: &str, reply: Option<&str>) -> Value {
    let fields = json!({"request": request, "capabilities": {"judgeDispatch": true}});
    let refused = f.ask("start", fields.clone());
    let id = relation_packet(&refused, request);
    f.assert_no_run();
    let mut again = fields;
    if let Some(reply) = reply {
        again["judgeReplies"] = json!({id: reply});
    }
    f.ask("start", again)
}

fn relation(value: &str) -> String {
    json!({"relation": value}).to_string()
}

#[test]
fn a_related_harness_reply_starts_retroactive() {
    let request = "Document the invoice export format";
    let mut f = Fixture::new("relation-judge-related");
    // The planning table keeps the signal judge out of this start.
    f.restart(&[("ADLC_NEXT_STEP_TABLE", "planning")]);
    let packet = judged_start(&mut f, request, Some(&relation("related")));
    f.assert_existing_run(&packet, request);
    assert_no_relation_question(&packet);
}

#[test]
fn an_unrelated_harness_reply_refuses_without_git_changes() {
    let request = "Add a payment retry";
    let mut f = Fixture::new("relation-judge-unrelated");
    let before = f.snapshot();
    let packet = judged_start(&mut f, request, Some(&relation("unrelated")));
    assert!(is_refusal(&packet), "{packet}");
    assert_eq!(
        packet["refusal"]["code"], "retroactive-unrelated-request",
        "{packet}"
    );
    assert!(packet["run"].is_null(), "{packet}");
    f.assert_no_run();
    assert_eq!(f.snapshot(), before);
    // The refused start removes its start lock.
    let locks: Vec<_> = std::fs::read_dir(f.repo.join(".git/adlc-next"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("start-") && name.ends_with(".lock"))
        .collect();
    assert!(locks.is_empty(), "{locks:?}");
}

#[test]
fn an_unclear_invalid_or_missing_harness_reply_asks_the_owner() {
    let invalid = json!({"relation": "maybe"}).to_string();
    let extra = json!({"relation": "related", "why": "synthetic"}).to_string();
    let unclear = relation("unclear");
    for reply in [
        Some(unclear.as_str()),
        Some(invalid.as_str()),
        Some(extra.as_str()),
        Some("related"),
        Some(""),
        None,
    ] {
        let mut f = Fixture::new("relation-judge-unclear");
        let before = f.snapshot();
        let packet = judged_start(&mut f, AMBIGUOUS, reply);
        assert_eq!(packet["ok"], true, "{reply:?}: {packet}");
        assert!(packet["run"].is_null(), "{packet}");
        question_id(&packet);
        assert_eq!(f.snapshot(), before);
        // The pending question comes back without another dispatch.
        let again = f.ask(
            "start",
            json!({"request": AMBIGUOUS, "capabilities": {"judgeDispatch": true}}),
        );
        assert_eq!(again["questions"], packet["questions"], "{again}");
        let next = f.ask("next", json!({}));
        assert_eq!(next["questions"], packet["questions"], "{next}");
        f.assert_no_run();
    }
    #[cfg(unix)]
    unborn_pull_request_asks_the_owner();
}

/// A pull request whose head cannot be read must ask even before the first commit.
#[cfg(unix)]
fn unborn_pull_request_asks_the_owner() {
    use std::os::unix::fs::PermissionsExt;

    const LINK: &str = "https://github.com/example/project/pull/7";
    for op in ["command", "start"] {
        let scratch = adlc_conformance::target_scratch!("unborn-pr-question");
        let repo = scratch.join("repo");
        std::fs::create_dir(&repo).unwrap();
        support::init_repo(&repo);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/example/project.git",
            ],
        );
        let head = std::fs::read(repo.join(".git/HEAD")).unwrap();
        let log = scratch.join("gh.log");
        let gh = scratch.join("gh");
        std::fs::write(
            &gh,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 1\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let settings = scratch.join("settings.json");
        let mut serve = Serve::start_with_env(
            Path::new(support::BIN),
            &repo,
            &[
                ("ADLC_NEXT_GH", gh.to_str().unwrap()),
                ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ],
        )
        .unwrap();
        let mut request = json!({"id":"unborn","session":"unborn","op":op});
        if op == "command" {
            request["arguments"] = json!(LINK);
        } else {
            request["request"] = json!(LINK);
        }
        let reply = serve
            .ask(&request.to_string(), Duration::from_secs(65))
            .unwrap();
        assert_eq!(reply["waitingFor"], "owner", "{op}: {reply}");
        assert_eq!(
            reply["questions"][0]["options"],
            json!(["Retry PR", "New work"]),
            "{op}: {reply}"
        );
        assert!(
            reply["run"].is_null() && reply["worktree"].is_null(),
            "{op}: {reply}"
        );
        let question = reply["questions"][0]["id"].as_str().expect("question id");
        let retried = serve.ask(
            &json!({"id":"retry","session":"unborn","op":"answer","question":question,"text":"Retry PR"}).to_string(),
            Duration::from_secs(65),
        ).unwrap();
        assert_eq!(retried["waitingFor"], "owner", "{op}: {retried}");
        assert_eq!(
            retried["questions"][0]["options"],
            json!(["Retry PR", "New work"]),
            "{op}: {retried}"
        );
        assert_ne!(retried["questions"][0]["id"], question, "{op}: {retried}");
        let new = serve.ask(
            &json!({"id":"new","session":"unborn","op":"answer","question":retried["questions"][0]["id"],"text":"New work"}).to_string(),
            Duration::from_secs(65),
        ).unwrap();
        assert_eq!(new["waitingFor"], "owner", "{op}: {new}");
        assert!(
            new["run"].is_null() && new["worktree"].is_null(),
            "{op}: {new}"
        );
        assert_eq!(
            std::fs::read_to_string(&log)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            [
                "api repos/example/project/pulls/7",
                "api repos/example/project/pulls/7"
            ],
            "{op}"
        );
        assert_eq!(std::fs::read(repo.join(".git/HEAD")).unwrap(), head, "{op}");
        assert_eq!(git(&repo, &["status", "--porcelain"]), "", "{op}");
        assert!(!repo.join(".adlc/changes").exists(), "{op}");
        let runs = repo.join(".git/adlc-next/runs");
        assert!(
            !runs.exists() || std::fs::read_dir(&runs).unwrap().next().is_none(),
            "{op}"
        );
    }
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
    assert_eq!(f.state(&run)["retroactive"]["head"], f.head);
}

#[test]
fn status_keeps_a_pending_request_question_without_starting_a_run() {
    let mut f = Fixture::new("relation-pending-status");
    let before = f.snapshot();
    let question = question_id(&f.start_ambiguous());

    let status = f.ask("status", json!({}));
    assert_eq!(
        status["refusal"]["code"], "retroactive-choice-pending",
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
fn ambiguous_request_can_select_new_work_without_touching_the_branch() {
    let mut f = Fixture::new("relation-new");
    let before = f.snapshot();
    let question = question_id(&f.start_ambiguous());
    let packet = f.answer(&question, "New work");
    assert!(is_refusal(&packet), "{packet}");
    assert_eq!(
        packet["refusal"]["code"], "retroactive-unrelated-request",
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
        declined["refusal"]["code"], "retroactive-unrelated-request",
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
        refused["refusal"]["code"], "retroactive-unrelated-request",
        "{refused}"
    );
}

#[test]
fn pending_next_survives_a_serve_restart_without_another_judge_dispatch() {
    let mut f = Fixture::new("relation-pending-restart");
    let before = f.snapshot();
    let first = judged_start(&mut f, AMBIGUOUS, Some(&relation("unclear")));
    let question = question_id(&first);

    let fields = json!({"request": AMBIGUOUS, "capabilities": {"judgeDispatch": true}});
    let repeated = f.ask("start", fields.clone());
    assert_eq!(repeated["questions"], first["questions"], "{repeated}");

    let next = f.ask("next", json!({}));
    assert_eq!(next["ok"], true, "{next}");
    assert_eq!(next["questions"], first["questions"], "{next}");
    assert_eq!(next["request"], first["request"], "{next}");
    assert_eq!(next["retroactive"], first["retroactive"], "{next}");
    f.assert_no_run();

    f.restart(&[]);
    let resumed = f.ask("next", json!({}));
    assert_eq!(resumed["ok"], true, "{resumed}");
    assert_eq!(resumed["questions"], first["questions"], "{resumed}");
    assert_eq!(resumed["request"], first["request"], "{resumed}");
    assert_eq!(resumed["retroactive"], first["retroactive"], "{resumed}");
    let repeated = f.ask("start", fields);
    assert_eq!(repeated["questions"], first["questions"], "{repeated}");
    f.assert_no_run();

    let declined = f.answer(&question, "New work");
    assert_eq!(
        declined["refusal"]["code"], "retroactive-unrelated-request",
        "{declined}"
    );
    f.assert_no_run();
    assert_eq!(f.snapshot(), before);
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

/// A request that names an issue. Its start reads the issue while it holds the start lock.
#[cfg(unix)]
const REQUEST_WITH_ISSUE: &str = "Document the invoice export format and fix example/project#123";

/// The first start holds the branch start lock while the fake `gh` reads its named issue.
#[cfg(unix)]
fn concurrent_starts_wait_for_the_first(
    label: &str,
    second_session: &'static str,
    second_request: &'static str,
) {
    use std::{sync::mpsc, thread};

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

    let tools = support::IssueTools::holding();
    let mut f = Fixture::new(label);
    // This fixed table avoids a signal judge after the relation judge.
    f.restart(&[("ADLC_NEXT_STEP_TABLE", "planning")]);
    let path = tools.path().to_str().unwrap().to_owned();
    let mut first = Fixture::serve(
        &f.repo,
        &[("ADLC_NEXT_STEP_TABLE", "planning"), ("PATH", &path)],
    );
    let request = REQUEST_WITH_ISSUE;
    let fields = json!({"id":"first", "session":"first-session", "op":"start", "request":request, "capabilities":{"judgeDispatch":true}});
    let refused = first
        .ask(&fields.to_string(), Duration::from_secs(30))
        .unwrap();
    let packet = relation_packet(&refused, request);
    let mut fields = fields;
    fields["judgeReplies"] = json!({packet: relation("related")});
    let worker = thread::spawn(move || {
        first
            .ask(&fields.to_string(), Duration::from_secs(120))
            .unwrap()
    });

    // The first start reads its named issue after it opens the run folder, and still holds
    // the start lock.
    tools.wait_until_held();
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
    assert_no_pending_questions(&f.repo.join(".git/adlc-next/retroactive-pending"));

    tools.release();
    let started = worker.join().unwrap();
    let second = match early {
        Ok(reply) => panic!("competing start finished while the first start held: {reply:?}"),
        Err(mpsc::RecvTimeoutError::Timeout) => second_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("competing start did not finish after the first start was released")
            .unwrap(),
        Err(error) => panic!("competing start failed while the first start held: {error}"),
    };
    second_worker.join().unwrap();

    let run = f.assert_existing_run(&started, request);
    assert_eq!(f.state(&run)["session"], "first-session");
    assert!(is_refusal(&second), "{second}");
    assert_eq!(second["refusal"]["code"], "run-open", "{second}");
    assert_no_relation_question(&second);
    assert_no_pending_questions(&f.repo.join(".git/adlc-next/retroactive-pending"));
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
    assert_no_pending_questions(&f.repo.join(".git/adlc-next/retroactive-pending"));
    assert_eq!(std::fs::read_dir(runs).unwrap().count(), 1);
}

/// Concurrent starts on one branch wait while the first start holds the start lock: a second
/// session's, and a duplicate start of the winning session, which it does not block.
#[cfg(unix)]
#[test]
fn concurrent_starts_on_one_branch_wait_while_the_first_start_holds() {
    for (fixture, session, request) in [
        (
            "relation-start-lock",
            "second-session",
            "Check these commits",
        ),
        (
            "relation-start-lock-same-session",
            "first-session",
            REQUEST_WITH_ISSUE,
        ),
    ] {
        eprintln!("second start: {session}");
        concurrent_starts_wait_for_the_first(fixture, session, request);
    }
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
    assert_eq!(packet["refusal"]["code"], "retroactive-choice-run-open");
    assert_eq!(f.state(&run), original);
    for op in ["next", "done", "approve", "status", "why"] {
        let reply = f.ask(op, json!({}));
        assert_eq!(
            reply["refusal"]["code"], "retroactive-choice-run-open",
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
            reply["refusal"]["code"], "retroactive-choice-run-open",
            "{reply}"
        );
        assert_eq!(f.state(&run), original, "{op}: {reply}");
    }
    let runs = f.repo.join(".git/adlc-next/runs");
    assert_eq!(std::fs::read_dir(runs).unwrap().count(), 1);
    assert_eq!(f.state(&run), original);
    assert_eq!(f.snapshot(), before);
}
