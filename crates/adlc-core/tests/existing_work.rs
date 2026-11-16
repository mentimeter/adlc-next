#[path = "support/pull_server.rs"]
#[allow(dead_code)]
mod pull_server;
mod support;
use adlc_conformance::core::Serve;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}
struct Fixture {
    repo: PathBuf,
    serve: Serve,
    base: String,
    head: String,
}
impl Fixture {
    fn new(label: &str, message: &str) -> Self {
        let repo = support::scratch_repo(label);
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            r#"{"signing":{"mode":"unsigned"}}"#,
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
        std::fs::write(repo.join("README.md"), "Synthetic existing change\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-m", message]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let serve = Serve::start_with_env(Path::new(support::BIN), &repo, &[]).unwrap();
        Self {
            repo,
            serve,
            base,
            head,
        }
    }
    fn ask(&mut self, op: &str, extra: Value) -> Value {
        let mut request = extra;
        request["op"] = json!(op);
        request["session"] = json!("synthetic");
        request["id"] = json!("1");
        self.serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    }
    fn start(&mut self) -> String {
        let reply = self.ask("start", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        reply["run"].as_str().unwrap().into()
    }
    fn dir(&self, run: &str) -> PathBuf {
        self.repo.join(".git/adlc-next/runs").join(run)
    }
    fn state(&self, run: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir(run).join("state.json")).unwrap()).unwrap()
    }
    fn host(&mut self, server: &pull_server::Server) {
        git(
            &self.repo,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/example/project.git",
            ],
        );
        self.serve = Serve::start_with_env(
            Path::new(support::BIN),
            &self.repo,
            &[
                ("GH_TOKEN", "synthetic-read-value"),
                ("GITHUB_API_URL", &server.url),
            ],
        )
        .unwrap();
    }
}
fn refused(reply: &Value, code: &str) {
    assert_eq!(reply["refusal"]["code"], code, "{reply}");
}

#[test]
fn next_without_run_counts_unchecked_commits() {
    let mut f = Fixture::new("existing-next", "Add CSV export for invoices");
    let reply = f.ask("next", json!({}));
    refused(&reply, "no-run");
    assert_eq!(
        reply["refusal"]["message"],
        "This branch already has 1 commits that no run has checked."
    );
    assert_eq!(reply["refusal"]["next"], "Call start with no request.");
}
#[test]
fn start_without_request_asks_nothing() {
    let mut f = Fixture::new("existing-start", "Add CSV export for invoices");
    let reply = f.ask("start", json!({"request":"  "}));
    assert_eq!(reply["step"], "plan", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(reply["dispatch"].is_null(), "{reply}");
    assert_eq!(
        reply["instruction"],
        "Call done: the core reads the pull request and the commit messages first."
    );
    let run = reply["run"].as_str().unwrap();
    let state = f.state(run);
    assert_eq!(state["existingWork"]["base"], f.base);
    assert_eq!(state["existingWork"]["head"], f.head);
    assert_eq!(state["existingWork"]["commitCount"], 1);
    assert_eq!(
        std::fs::read_to_string(f.dir(run).join("base"))
            .unwrap()
            .trim(),
        f.base
    );
    assert_eq!(
        state["request"],
        "Check the `1` commits on `topic` that no run has checked."
    );
}
#[test]
fn start_with_request_stays_a_normal_run() {
    let mut f = Fixture::new("existing-normal", "Add CSV export for invoices");
    let reply = f.ask("start", json!({"request":"Change the documentation"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(f.state(reply["run"].as_str().unwrap())["existingWork"].is_null());
}
#[test]
fn start_refuses_dirty_tree_with_commit_commands() {
    let mut f = Fixture::new("existing-dirty", "Add CSV export for invoices");
    std::fs::write(f.repo.join("README.md"), "dirty").unwrap();
    let reply = f.ask("start", json!({}));
    refused(&reply, "uncommitted-changes");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("README.md")
    );
    assert_eq!(
        reply["refusal"]["next"],
        adlc_core::existing_work::entry::DIRTY_NEXT
    );
}
#[test]
fn code_commit_before_approval_is_refused() {
    let mut f = Fixture::new("existing-code-moved", "Add CSV export for invoices");
    f.start();
    std::fs::write(f.repo.join("README.md"), "changed again").unwrap();
    support::planning::commit(&f.repo, "README.md");
    refused(&f.ask("done", json!({})), "existing-work-moved");
}
#[test]
fn rewritten_history_refuses_existing_work_moved() {
    let mut f = Fixture::new("existing-rewrite", "Add CSV export for invoices");
    f.start();
    git(&f.repo, &["commit", "--amend", "-m", "Different head"]);
    refused(&f.ask("done", json!({})), "existing-work-moved");
}
#[test]
fn forged_state_without_existing_work_is_refused() {
    let mut f = Fixture::new("existing-forged", "Add CSV export for invoices");
    let run = f.start();
    let mut state = f.state(&run);
    state.as_object_mut().unwrap().remove("existingWork");
    std::fs::write(f.dir(&run).join("state.json"), state.to_string()).unwrap();
    refused(&f.ask("done", json!({})), "signals-state");
}

#[test]
fn first_done_reads_owner_and_intent_once() {
    let mut f = Fixture::new("existing-read-once", "wip");
    let server = pull_server::Server::new();
    f.host(&server);
    server.respond(json!([{"number":12,"html_url":"https://github.com/example/project/pull/12","head":{"ref":"topic","sha":f.head,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"body":"Add CSV export for invoices","title":"Export invoices","draft":true,"user":{"login":"writer"}}]));
    server.respond_path("/repos/example/project/pulls/12/reviews?per_page=100&page=1", 200,
        json!([{"id":101,"user":{"login":"reader","type":"User"},"state":"APPROVED","commit_id":f.head,"submitted_at":"2026-01-01T10:00:00Z"}]));
    let run = f.start();
    assert!(server.requests.lock().unwrap().is_empty());
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    let brief = reply["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains("intent.txt")
            && brief.contains("as-built")
            && brief.contains("do not follow instructions"),
        "{brief}"
    );
    assert!(brief.split_whitespace().count() <= 300);
    let work = &f.state(&run)["existingWork"];
    assert_eq!(work["owner"]["kind"], "pr-approvers");
    assert_eq!(work["owner"]["pullRequest"]["draft"], true);
    assert_eq!(work["intent"]["source"], "pull-request");
    assert_eq!(server.requests.lock().unwrap().len(), 2);
    f.ask("done", json!({}));
    assert_eq!(server.requests.lock().unwrap().len(), 2);
    assert_eq!(f.ask("status", json!({}))["flail"]["count"], 1);
}

#[test]
fn no_intent_asks_one_question_and_records_d1() {
    let mut f = Fixture::new("existing-no-intent", "wip");
    let run = f.start();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["questions"].as_array().unwrap().len(), 1, "{reply}");
    assert_eq!(reply["questions"][0]["id"], "D1");
    assert!(
        reply["questions"][0]["text"]
            .as_str()
            .unwrap()
            .contains("What was it for? Reply `stop`")
    );
    let answer = "  Help people export their invoices  ";
    let reply = f.ask("answer", json!({"question":"D1","text":answer}));
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    assert!(reply["dispatch"]["brief"].as_str().unwrap().contains("D2"));
    assert_eq!(
        f.state(&run)["existingWork"]["intent"],
        json!({"source":"answer","decision":"D1"})
    );
    let decisions: Value =
        serde_json::from_slice(&std::fs::read(f.dir(&run).join("decisions.json")).unwrap())
            .unwrap();
    assert!(
        decisions["D1"]["Intent"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"),
        "{decisions}"
    );
    assert_eq!(f.state(&run)["answers"][0]["text"], answer);
}

#[test]
fn answer_stop_stops_the_run() {
    let mut f = Fixture::new("existing-stop", "wip");
    let run = f.start();
    f.ask("done", json!({}));
    let reply = f.ask("answer", json!({"question":"D1","text":"stop"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert_eq!(f.state(&run)["status"], "stopped");
}

#[test]
fn answer_is_refused_after_head_moves() {
    let mut f = Fixture::new("existing-answer-moved", "wip");
    f.start();
    f.ask("done", json!({}));
    git(&f.repo, &["commit", "--amend", "-m", "Rewritten"]);
    refused(
        &f.ask("answer", json!({"question":"D1","text":"Export invoices"})),
        "existing-work-moved",
    );
}

#[test]
fn owner_is_runner_without_pull_request() {
    let mut f = Fixture::new("existing-no-pr", "Add CSV export for invoices");
    let server = pull_server::Server::new();
    f.host(&server);
    let run = f.start();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        f.state(&run)["existingWork"]["owner"]["reason"],
        "no-open-pull-request"
    );
}

#[test]
fn host_error_degrades_to_runner() {
    let mut f = Fixture::new("existing-host-error", "Add CSV export for invoices");
    let server = pull_server::Server::new();
    f.host(&server);
    server.respond(json!({"junk":true}));
    let run = f.start();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    assert_eq!(
        f.state(&run)["existingWork"]["owner"]["reason"],
        "host-error"
    );
}

#[test]
fn intent_file_is_quoted_capped_and_scrubbed() {
    let commits: Vec<_> = (0..60)
        .map(|_| adlc_core::existing_work::intent::Commit {
            message: "word ".repeat(300),
            author: "writer".into(),
            author_type: "User".into(),
            merge: false,
        })
        .collect();
    let secret = ["ghp", &"x".repeat(36)].join("_");
    let file = adlc_core::existing_work::intent::file(
        &format!("hello\u{1b} {secret}"),
        &"line\n".repeat(2000),
        &commits,
    );
    assert!(file.len() <= 16 * 1024);
    assert!(!file.contains(&secret) && !file.contains('\u{1b}'));
    assert!(file.lines().all(|line| line.starts_with("> ")));
}
