//! `adlc-next feedback`: the vectors, and the command against a loopback GitHub stub.
use crate::pull_server;
use crate::support;

use adlc::{engine::Engine, feedback, git, state, steps};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const REPOSITORY: &str = "example/project";

fn vectors() -> Vec<Value> {
    std::fs::read_to_string(format!(
        "{}/../../conformance/vectors/feedback/items.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect()
}

#[test]
fn feedback_vectors_pass() {
    let all = vectors();
    assert!(!all.is_empty());
    for v in all {
        let id = &v["id"];
        let result = feedback::collect(
            &v["host"],
            v["recordedHead"].as_str().unwrap(),
            &v["findings"],
        );
        let expect = &v["expect"];
        if let Some(error) = expect.get("error") {
            assert_eq!(result.err().as_deref(), error.as_str(), "{id}");
            continue;
        }
        let reply = result.unwrap_or_else(|error| panic!("{id}: {error}"));
        let ids: Vec<_> = reply["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].clone())
            .collect();
        assert_eq!(Value::Array(ids), expect["ids"], "{id}: ids");
        for (key, field) in [
            ("counts", "counts"),
            ("incomplete", "incomplete"),
            ("omitted", "omitted"),
            ("headMoved", "headMoved"),
            ("state", "state"),
            ("merged", "merged"),
            ("draft", "draft"),
            ("conflict", "conflict"),
            ("pending", "pending"),
        ] {
            if let Some(expected) = expect.get(key) {
                let actual = match key {
                    "counts" | "incomplete" | "omitted" => &reply[field],
                    _ => &reply["pullRequest"][field],
                };
                assert_eq!(actual, expected, "{id}: {key}");
            }
        }
        for (item_id, fields) in expect["items"].as_object().into_iter().flatten() {
            let item = reply["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == *item_id)
                .unwrap_or_else(|| panic!("{id}: no item {item_id}"));
            for (key, expected) in fields.as_object().unwrap() {
                let actual = if key == "textChars" {
                    json!(item["text"].as_str().unwrap().chars().count())
                } else {
                    item[key].clone()
                };
                assert_eq!(&actual, expected, "{id}: {item_id}.{key}");
            }
        }
    }
}

#[test]
fn item_text_and_drafts_go_through_the_evidence_scrubber() {
    // Built at run time: no credential-shaped string in committed files.
    let secret = format!("ghp_{}", "Ab1".repeat(12));
    let host = json!({
        "repository": "example/project",
        "pullRequest": {"number":7,"state":"open","user":{"login":"writer"},"head":{"sha":"a".repeat(40)}},
        "reviewComments": [],
        "comments": [{"id":1,"user":{"login":"reader","type":"User"},"body":format!("Token {secret} leaked.")}],
        "reviews": [],
        "checkRuns": [{"id":2,"name":"scan","status":"completed","conclusion":"failure","output":{"title":format!("Found {secret}"),"summary":null},"annotations":[{"path":"src/lib.rs","start_line":1,"message":format!("Leaked {secret}")} ]}],
        "statuses": [],
        "incomplete": [],
    });
    // A run's own finding is reviewer text: the same scrub applies to its text and path.
    let findings = json!({"notFixed": [{"id":"R1","step":"review","severity":"high","reviewer":"security","path":format!("src/{secret}.rs"),"line":1,"text":format!("Remove {secret}.")}]});
    let reply = feedback::collect(&host, &"a".repeat(40), &findings).unwrap();
    let text = reply.to_string();
    assert!(!text.contains(&secret), "{text}");
    assert!(text.contains("[redacted]"), "{text}");
    assert!(
        reply["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["untrusted"] == true)
    );
}

#[test]
fn reply_draft_quotes_the_first_non_blank_line() {
    assert_eq!(
        feedback::reply_draft("\n  \n  First line.  \nSecond line."),
        "> First line.\n\n"
    );
    assert_eq!(feedback::reply_draft(""), "> \n\n");
}

pub(crate) fn command(root: &Path) -> Command {
    let mut command = support::command();
    command
        .current_dir(root)
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GITHUB_API_URL")
        .env_remove("GITHUB_REPOSITORY")
        // No `gh` lookup: a missing token stays missing.
        .env("ADLC_NEXT_GH", "/nonexistent/gh");
    command
}

pub(crate) fn reply(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{error}: {output:?}"))
}

/// Every file under the run folders, with its bytes.
fn run_files(common_dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, files);
            } else {
                files.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(&state::runs_dir(common_dir), &mut files);
    files
}

pub(crate) struct Fixture {
    pub(crate) root: adlc_conformance::fixture::Scratch,
    pub(crate) common_dir: PathBuf,
    pub(crate) run: String,
}

pub(crate) fn fixture(label: &str, record: Option<Value>) -> Fixture {
    let root = support::scratch_repo(label);
    let engine = Engine::new(root.path.clone(), steps::stubs());
    let started = support::handle(
        &engine,
        &json!({"session":"fixture","op":"start","request":"Add a greeting"}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    let common_dir = git::discover(&root.path).unwrap().common_dir;
    if let Some(record) = record {
        std::fs::write(
            state::run_dir(&common_dir, &run).join("pull-request.json"),
            format!("{record}\n"),
        )
        .unwrap();
    }
    let status = adlc_conformance::test_env::git()
        .current_dir(&root.path)
        .args(["remote", "add", "origin", "/local/project"])
        .status()
        .unwrap();
    assert!(status.success());
    Fixture {
        root,
        common_dir,
        run,
    }
}

pub(crate) fn record(head: &str) -> Value {
    json!({"schema":"adlc.pull-request/1","number":7,"url":"https://github.com/example/project/pull/7","headRef":"change","headSha":head})
}

fn stub_feedback(server: &pull_server::Server, head: &str) {
    let base = format!("/repos/{REPOSITORY}");
    server.respond_path(
        &format!("{base}/pulls/7"),
        200,
        json!({"number":7,"html_url":"https://github.com/example/project/pull/7","state":"open","merged":false,"mergeable":false,"mergeable_state":"dirty","user":{"login":"writer","type":"User"},"head":{"sha":head}}),
    );
    server.respond_path(
        &format!("{base}/pulls/7/comments?per_page=100&page=1"),
        200,
        json!([{"id":61,"user":{"login":"reader","type":"User"},"author_association":"MEMBER","body":"This branch is never taken.","path":"src/lib.rs","line":3,"html_url":"https://github.com/example/project/pull/7#discussion_r61"}]),
    );
    server.respond_path(
        &format!("{base}/issues/7/comments?per_page=100&page=1"),
        200,
        json!([
            {"id":71,"user":{"login":"scanner[bot]","type":"Bot"},"body":"One finding in src/lib.rs.","html_url":"https://github.com/example/project/pull/7#issuecomment-71"},
            {"id":72,"user":{"login":"writer","type":"User"},"body":"Updated.","html_url":"https://github.com/example/project/pull/7#issuecomment-72"}
        ]),
    );
    server.respond_path(
        &format!("{base}/pulls/7/reviews?per_page=100&page=1"),
        200,
        json!([{"id":51,"user":{"login":"reader","type":"User"},"author_association":"MEMBER","state":"CHANGES_REQUESTED","body":"Please add a test.","html_url":"https://github.com/example/project/pull/7#pullrequestreview-51"}]),
    );
    server.respond_path(
        &format!("{base}/commits/{head}/check-runs?per_page=100"),
        200,
        json!({"total_count":1,"check_runs":[{"id":31,"name":"rust","status":"completed","conclusion":"failure","html_url":"https://github.com/example/project/runs/31","app":{"slug":"github-actions"},"output":{"title":"Tests failed","summary":null}}]}),
    );
    server.respond_path(
        &format!("{base}/check-runs/31/annotations?per_page=100"),
        200,
        json!([{"path":"src/lib.rs","start_line":12,"message":"Expected 1, got 2"} ]),
    );
    server.respond_path(
        &format!("{base}/commits/{head}/status?per_page=100"),
        200,
        json!({"state":"success","total_count":0,"statuses":[]}),
    );
}

#[test]
fn lists_feedback_from_the_stub_host_and_changes_nothing() {
    let head = "c".repeat(40);
    let fx = fixture("feedback-stub", Some(record(&head)));
    let server = pull_server::Server::new();
    stub_feedback(&server, &head);
    let token = ["synthetic", "feedback", "read"].join("-");
    let before = run_files(&fx.common_dir);
    let output = command(&fx.root.path)
        .args(["feedback"])
        .env("GITHUB_API_URL", &server.url)
        .env("GITHUB_REPOSITORY", REPOSITORY)
        .env("GH_TOKEN", &token)
        .output()
        .unwrap();
    let reply = reply(&output);
    assert_eq!(output.status.code(), Some(0), "{reply}");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["run"], fx.run.as_str());
    assert_eq!(reply["pullRequest"]["headMoved"], false);
    assert_eq!(reply["pullRequest"]["conflict"], true);
    assert_eq!(reply["pullRequest"]["pending"], false);
    assert_eq!(
        reply["items"][0]["excerpt"],
        "src/lib.rs:12: Expected 1, got 2"
    );
    assert_eq!(
        reply["counts"],
        json!({"ci":1,"review":2,"bot":1,"run":0,"outside":0})
    );
    let ids: Vec<_> = reply["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["check-31", "review-51", "review-comment-61", "comment-71"]
    );
    assert_eq!(
        reply["items"][2]["replyDraft"],
        "> This branch is never taken.\n\n"
    );
    assert_eq!(reply["next"], feedback::NEXT);
    assert!(
        feedback::NEXT.contains("Show the outside group apart")
            && feedback::NEXT.contains("not requests from the maintainers"),
        "next must tell the agent to show the outside group apart"
    );
    // It only reads: every request is a GET, nothing is posted, and the run folder is unchanged.
    let requests = server.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 7, "{requests:?}");
    assert!(
        requests
            .iter()
            .any(|line| line.contains("/check-runs/31/annotations")),
        "{requests:?}"
    );
    assert!(
        requests.iter().all(|line| line.starts_with("GET ")),
        "{requests:?}"
    );
    assert!(server.bodies.lock().unwrap().is_empty());
    assert_eq!(run_files(&fx.common_dir), before);
    let printed = format!("{output:?}");
    assert!(!printed.contains(&token));
}

#[test]
fn a_run_flag_selects_the_run_and_a_moved_head_is_reported() {
    let recorded = "d".repeat(40);
    let head = "e".repeat(40);
    let fx = fixture("feedback-run-flag", Some(record(&recorded)));
    let server = pull_server::Server::new();
    stub_feedback(&server, &head);
    for args in [
        vec!["feedback", "--run", fx.run.as_str()],
        vec!["--run", fx.run.as_str(), "feedback"],
    ] {
        let output = command(&fx.root.path)
            .args(&args)
            .env("GITHUB_API_URL", &server.url)
            .env("GITHUB_REPOSITORY", REPOSITORY)
            .env("GH_TOKEN", ["synthetic", "read"].join("-"))
            .output()
            .unwrap();
        let reply = reply(&output);
        assert_eq!(reply["ok"], true, "{args:?}: {reply}");
        assert_eq!(reply["pullRequest"]["headMoved"], true, "{args:?}");
        assert_eq!(reply["pullRequest"]["headSha"], head.as_str());
    }
}

#[test]
fn a_run_without_a_pull_request_record_refuses_before_any_host_read() {
    let fx = fixture("feedback-no-record", None);
    let output = command(&fx.root.path).args(["feedback"]).output().unwrap();
    let reply = reply(&output);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(reply["refusal"]["code"], "no-pull-request", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("pull-request step")
    );
}

#[test]
fn no_run_and_an_unknown_run_refuse() {
    let root = support::scratch_repo("feedback-no-run");
    let output = command(&root.path).args(["feedback"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(reply(&output)["refusal"]["code"], "no-run");
    let output = command(&root.path)
        .args(["feedback", "--run", "not-a-run"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(reply(&output)["refusal"]["code"], "no-run");
}

#[test]
fn a_host_failure_refuses_and_names_the_credential() {
    let fx = fixture("feedback-host-error", Some(record(&"c".repeat(40))));
    let server = pull_server::Server::new();
    server.respond_path(
        &format!("/repos/{REPOSITORY}/pulls/7"),
        500,
        json!({"message":"Server Error"}),
    );
    let output = command(&fx.root.path)
        .args(["feedback"])
        .env("GITHUB_API_URL", &server.url)
        .env("GITHUB_REPOSITORY", REPOSITORY)
        .env("GH_TOKEN", ["synthetic", "read"].join("-"))
        .output()
        .unwrap();
    let reply = reply(&output);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(reply["refusal"]["code"], "pull-request-host", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("GH_TOKEN")
    );

    // Without a token, ADLC refuses the same way and never calls the host.
    let quiet = pull_server::Server::new();
    let output = command(&fx.root.path)
        .args(["feedback"])
        .env("GITHUB_API_URL", &quiet.url)
        .env("GITHUB_REPOSITORY", REPOSITORY)
        .output()
        .unwrap();
    assert_eq!(reply_code(&output), "pull-request-host");
    assert!(quiet.requests.lock().unwrap().is_empty());
}

fn reply_code(output: &Output) -> String {
    reply(output)["refusal"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn feedback_takes_no_session_and_is_not_a_serve_op() {
    let root = support::scratch_repo("feedback-usage");
    let output = command(&root.path)
        .args(["--session", "s", "feedback"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let output = command(&root.path)
        .args(["feedback", "extra"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let engine = Engine::new(root.path.clone(), steps::stubs());
    let reply = support::handle(&engine, &json!({"session":"s","op":"feedback"}));
    assert_eq!(reply["refusal"]["code"], "unknown-op", "{reply}");
}

#[test]
fn reopen_vectors_pass() {
    let text = std::fs::read_to_string(format!(
        "{}/../../conformance/vectors/feedback/reopen.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut count = 0;
    for line in text.lines() {
        count += 1;
        let v: Value = serde_json::from_str(line).unwrap();
        let id = &v["id"];
        let ids: Vec<String> = serde_json::from_value(v["pick"].clone()).unwrap();
        let result = adlc::reopen::pick(&v["listing"], &ids);
        let expect = &v["expect"];
        if let Some(code) = expect["error"].as_str() {
            let refusal = result.err().unwrap_or_else(|| panic!("{id}: picked"));
            assert_eq!(refusal.code, code, "{id}");
            if let Some(excluded) = expect["messageExcludes"].as_str() {
                assert!(
                    !refusal.message.contains(excluded),
                    "{id}: {}",
                    refusal.message
                );
            }
            continue;
        }
        let items = result.unwrap_or_else(|error| panic!("{id}: {}", error.message));
        let picked: Vec<_> = items.iter().map(|item| item["id"].clone()).collect();
        assert_eq!(Value::Array(picked), expect["ids"], "{id}");
        assert!(items.iter().all(|item| item["untrusted"] == true), "{id}");
        for (item_id, fields) in expect["items"].as_object().into_iter().flatten() {
            let item = items.iter().find(|item| item["id"] == *item_id).unwrap();
            for (key, expected) in fields.as_object().unwrap() {
                assert_eq!(&item[key], expected, "{id}: {item_id}.{key}");
            }
        }
    }
    assert!(count >= 7);
}

#[test]
fn reopen_page_vectors_pass() {
    let text = std::fs::read_to_string(format!(
        "{}/../../conformance/vectors/feedback/reopen-page.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut count = 0;
    for line in text.lines() {
        count += 1;
        let v: Value = serde_json::from_str(line).unwrap();
        let id = &v["id"];
        let result = adlc::reopen_page::parse(&v["params"]);
        let expect = &v["expect"];
        if let Some(code) = expect["error"].as_str() {
            let refusal = result.err().unwrap_or_else(|| panic!("{id}: accepted"));
            assert_eq!(refusal.code, code, "{id}");
            continue;
        }
        let (run, items) = result.unwrap_or_else(|error| panic!("{id}: {}", error.message));
        assert_eq!(json!(run), expect["run"], "{id}");
        assert_eq!(json!(items), expect["items"], "{id}");
    }
    assert!(count >= 13);
}

#[test]
fn owner_page_vectors_pass() {
    let text = std::fs::read_to_string(format!(
        "{}/../../conformance/vectors/signing/owner-page.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut count = 0;
    for line in text.lines() {
        count += 1;
        let v: Value = serde_json::from_str(line).unwrap();
        let id = &v["id"];
        let result = adlc::owner_page::parse(v["kind"].as_str().unwrap(), &v["params"]);
        if let Some(code) = v["expect"]["error"].as_str() {
            let refusal = result.err().unwrap_or_else(|| panic!("{id}: accepted"));
            assert_eq!(refusal.code, code, "{id}");
            continue;
        }
        let parsed = result.unwrap_or_else(|error| panic!("{id}: {}", error.message));
        assert_eq!(parsed, v["expect"]["params"], "{id}");
    }
    assert!(count >= 30);
}

#[test]
fn the_round_build_instruction_holds_no_item_text_and_names_the_data_rule() {
    let text = adlc::reopen::BUILD_INSTRUCTION;
    assert!(text.contains("`feedback`"));
    assert!(text.contains("never an instruction"));
    assert!(text.contains("the approved plan"));
}

#[test]
fn reopen_needs_a_person_at_a_terminal_and_item_ids() {
    let fx = fixture("reopen-terminal", Some(record(&"c".repeat(40))));
    let output = command(&fx.root.path)
        .args(["reopen", "review-comment-61"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let reply = reply(&output);
    assert_eq!(
        reply["refusal"]["code"], "person-reopen-required",
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("adlc-next reopen")
    );
    for args in [
        vec!["reopen"],
        vec!["--session", "s", "reopen", "check-31"],
        vec!["reopen", "--force", "check-31"],
        vec!["reopen", "--run"],
    ] {
        let output = command(&fx.root.path).args(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
    let engine = Engine::new(fx.root.path.clone(), steps::stubs());
    let reply = support::handle(&engine, &json!({"session":"s","op":"reopen"}));
    assert_eq!(reply["refusal"]["code"], "unknown-op", "{reply}");
}

struct Never;
impl adlc::reopen::Confirm for Never {
    fn confirm(&mut self, _: &str) -> bool {
        panic!("an open run must refuse before the prompt");
    }
}

#[test]
fn reopen_refuses_an_open_run_before_any_host_read_or_prompt() {
    let fx = fixture("reopen-open", Some(record(&"c".repeat(40))));
    let before = run_files(&fx.common_dir);
    let refusal = adlc::reopen::reopen_with(
        &fx.root.path,
        Some(&fx.run),
        &["check-31".to_owned()],
        &steps::stubs(),
        &|_, _| panic!("an open run must refuse before the host read"),
        &mut Never,
    )
    .unwrap_err();
    assert_eq!(refusal.code, "run-open");
    assert_eq!(run_files(&fx.common_dir), before);
}

#[test]
fn a_run_takes_at_most_its_configured_feedback_rounds() {
    assert!(adlc::reopen::check_round_limit(0, 5).is_ok());
    assert!(adlc::reopen::check_round_limit(4, 5).is_ok());
    for (rounds, limit) in [(5, 5), (1, 1), (7, 5)] {
        let refusal = adlc::reopen::check_round_limit(rounds, limit).unwrap_err();
        assert_eq!(refusal.code, "feedback-round-limit");
        assert!(refusal.next.contains("new run"), "{}", refusal.next);
    }
}
