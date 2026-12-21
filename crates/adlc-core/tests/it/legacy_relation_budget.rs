//! Legacy serve budgets when a related request goes through the harness relation judge.
use crate::support;

use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

const REQUEST: &str = "Document the invoice export format";

use support::git;

fn repo(label: &str) -> (adlc_conformance::fixture::Scratch, String, String) {
    let repo = support::scratch_repo(label);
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
    (repo, base, head)
}

fn serve_command(repo: &Path) -> Command {
    let personal = repo.join(".git/personal");
    std::fs::create_dir_all(&personal).unwrap();
    let settings = personal.join("settings.json");
    let git_config = personal.join("gitconfig");
    std::fs::write(&settings, "{}\n").unwrap();
    std::fs::write(&git_config, "").unwrap();
    let mut command = adlc_conformance::core::isolated_command(support::BIN);
    command
        .arg("serve")
        .current_dir(repo)
        .env("ADLC_NEXT_SETTINGS", &settings)
        .env("HOME", &personal)
        .env("USERPROFILE", &personal)
        .env("XDG_CONFIG_HOME", &personal)
        .env("GH_CONFIG_DIR", &personal)
        .env("GIT_CONFIG_GLOBAL", &git_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_TOKEN", "")
        .env("GITHUB_TOKEN", "")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Send one request to a serve process. Returns its frames before the reply, and the reply.
fn ask(input: &mut impl Write, output: &mut impl BufRead, request: &Value) -> (Vec<Value>, Value) {
    writeln!(input, "{request}").unwrap();
    input.flush().unwrap();
    let mut frames = Vec::new();
    loop {
        let mut line = String::new();
        assert_ne!(
            output.read_line(&mut line).unwrap(),
            0,
            "serve closed its output"
        );
        let frame: Value = serde_json::from_str(&line).unwrap();
        if frame.get("ok").is_some() {
            return (frames, frame);
        }
        frames.push(frame);
    }
}

/// The packet id of a relation `judge-dispatch` refusal.
fn relation_packet(reply: &Value) -> String {
    assert_eq!(reply["refusal"]["code"], "judge-dispatch", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("retroactive relation"),
        "{reply}"
    );
    let brief = reply["refusal"]["dispatch"]["brief"].as_str().unwrap();
    let path = brief
        .split_once("Read the file ")
        .and_then(|(_, rest)| rest.split_once(" and follow it."))
        .map(|(path, _)| std::path::PathBuf::from(path))
        .expect("the brief names the packet file");
    path.file_stem().unwrap().to_str().unwrap().to_owned()
}

/// The start fields through the harness judge, with a related reply for `packet` when given.
fn judged_start(id: &str, session: &str, request: &str, packet: Option<&str>) -> Value {
    let mut fields = json!({
        "id": id, "session": session, "op": "start", "request": request,
        "replyBudget": true, "capabilities": {"judgeDispatch": true},
    });
    if let Some(packet) = packet {
        fields["judgeReplies"] = json!({packet: json!({"relation": "related"}).to_string()});
    }
    fields
}

fn run(request: &str, named_issue: bool, github_origin: bool) {
    let (repo, base, head) = repo("legacy-relation-budget");
    let server = github_origin.then(crate::pull_server::Server::new);
    if github_origin {
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/example/project.git",
            ],
        );
    }
    let mut command = serve_command(&repo);
    if let Some(server) = &server {
        command.env("GH_TOKEN", "synthetic-read-value");
        command.env("GITHUB_API_URL", &server.url);
    }
    // The planning table has no signal judgment, so only the relation goes to the judge.
    command.env("ADLC_NEXT_STEP_TABLE", "planning");
    #[cfg(unix)]
    let tools = named_issue.then(support::IssueTools::new);
    #[cfg(unix)]
    if let Some(tools) = &tools {
        command.env("PATH", tools.path());
    }
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    // The relation judgment goes to a harness subagent, so start waits for no judge.
    let (frames, refused) = ask(
        &mut input,
        &mut output,
        &judged_start("dispatch", "budget-test", request, None),
    );
    assert!(frames.is_empty(), "{frames:?}");
    let packet = relation_packet(&refused);
    let (frames, final_reply) = ask(
        &mut input,
        &mut output,
        &judged_start("legacy", "budget-test", request, Some(&packet)),
    );
    drop(input);
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    if named_issue || github_origin {
        // One legacy frame covers every remaining host read.
        assert_eq!(frames.len(), 1, "{frames:?}");
        let work = &frames[0];
        assert_eq!(work.as_object().unwrap().len(), 2, "{frames:?}");
        assert_eq!(work["id"], "legacy");
        let minimum = if named_issue && github_origin {
            55_000
        } else if github_origin {
            35_000
        } else {
            20_000
        };
        assert!(
            work["replyTimeoutMs"].as_u64().unwrap() >= minimum,
            "{frames:?}"
        );
    } else {
        assert!(frames.is_empty(), "{frames:?}");
    }
    if let Some(server) = &server {
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(requests[0].contains("/pulls?state=open&head=example%3Atopic&per_page=100"));
    }
    assert_eq!(final_reply["id"], "legacy");
    assert_eq!(final_reply["ok"], true, "{final_reply}");
    assert_eq!(final_reply["step"], "plan", "{final_reply}");
    let run = final_reply["run"].as_str().expect("run id");
    let run_dir = repo.join(".git/adlc-next/runs").join(run);
    let state: Value =
        serde_json::from_slice(&std::fs::read(run_dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["request"], request);
    assert_eq!(state["retroactive"]["base"], base);
    assert_eq!(state["retroactive"]["head"], head);
    assert_eq!(state["retroactive"]["intent"]["source"], "request");
    if named_issue {
        assert!(
            std::fs::read_to_string(run_dir.join("issue.md"))
                .unwrap()
                .contains("Synthetic issue")
        );
    }
}

#[test]
fn related_legacy_start_through_the_harness_judge_waits_for_no_judge() {
    for github_origin in [false, true] {
        run(REQUEST, false, github_origin);
    }
}

fn answer_resumes_start_with_one_unmarked_frame_and_publishes(phased: bool) {
    let (repo, base, head) = repo("legacy-answer-budget");
    let remote = repo.join(".git/remote.git");
    git(
        &repo,
        &[
            "init",
            "--bare",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ],
    );
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(
        &repo,
        &["push", "origin", &format!("{base}:refs/heads/main")],
    );

    // With no configured judge the ambiguous relation asks the owner. The fixture
    // table records unavailable steps, which creates evidence for publication.
    let mut child = serve_command(&repo)
        .env("ADLC_NEXT_STEP_TABLE", "signals-fixture")
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut start = json!({"id":"start", "session":"budget-test", "op":"start", "request":REQUEST, "replyBudget":true});
    if phased {
        start["replyPhases"] = json!(true);
    }
    writeln!(input, "{start}").unwrap();
    input.flush().unwrap();
    let mut start_frames = Vec::new();
    let pending = loop {
        let mut line = String::new();
        assert_ne!(output.read_line(&mut line).unwrap(), 0);
        let frame: Value = serde_json::from_str(&line).unwrap();
        if frame.get("ok").is_some() {
            break frame;
        }
        start_frames.push(frame);
    };
    if phased {
        assert_eq!(start_frames[0]["stage"], "git", "{start_frames:?}");
    } else {
        assert!(start_frames.is_empty(), "{start_frames:?}");
    }
    assert_eq!(pending["id"], "start", "{pending}");
    assert_eq!(pending["ok"], true, "{pending}");
    assert!(pending["run"].is_null(), "{pending}");
    let question = pending["questions"][0]["id"].as_str().unwrap();
    assert!(question.starts_with("retroactive-choice-"), "{pending}");

    let mut answer = json!({"id":"answer", "session":"budget-test", "op":"answer", "question":question, "text":"These commits", "replyBudget":true});
    if phased {
        answer["replyPhases"] = json!(true);
    }
    writeln!(input, "{answer}").unwrap();
    drop(input);
    let mut remaining = String::new();
    output.read_to_string(&mut remaining).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let frames: Vec<Value> = remaining
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_eq!(frames[0].as_object().unwrap().len(), 2, "{frames:?}");
    assert_eq!(frames[0]["id"], "answer");
    assert!(
        frames[0]["replyTimeoutMs"].as_u64().unwrap() >= 600_000,
        "{frames:?}"
    );
    let reply = &frames[1];
    assert_eq!(reply["id"], "answer");
    assert_eq!(reply["ok"], true, "{frames:?}");
    assert_eq!(reply["step"], "plan", "{frames:?}");
    let run = reply["run"].as_str().unwrap();
    let state: Value = serde_json::from_slice(
        &std::fs::read(
            repo.join(".git/adlc-next/runs")
                .join(run)
                .join("state.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(state["request"], REQUEST);
    assert_eq!(state["retroactive"]["base"], base);
    assert_eq!(state["retroactive"]["head"], head);
    assert_eq!(state["retroactive"]["intent"]["source"], "request");
    let local = adlc_evidence::local_refs(&repo, run).unwrap();
    assert!(!local.is_empty(), "the resumed start must create evidence");
    assert_eq!(adlc_evidence::local_refs(&remote, run).unwrap(), local);
}

#[test]
fn legacy_answer_resumes_start_with_one_unmarked_frame_and_publishes() {
    answer_resumes_start_with_one_unmarked_frame_and_publishes(false);
}

// Keep each serve process alive while its output is read on a separate thread.
// Killing it on drop also releases any branch lock after a failed assertion.
#[cfg_attr(not(unix), allow(dead_code))]
struct RunningStart {
    child: Child,
    frames: Receiver<Value>,
}

#[cfg_attr(not(unix), allow(dead_code))]
impl RunningStart {
    fn spawn(mut command: Command, request: Value) -> Self {
        let mut child = command.spawn().unwrap();
        writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, frames) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
                if send.send(frame).is_err() {
                    break;
                }
            }
        });
        Self { child, frames }
    }

    fn frame(&self) -> Value {
        self.frames
            .recv_timeout(Duration::from_secs(30))
            .expect("serve did not send the expected frame")
    }
}

impl Drop for RunningStart {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The first start holds the branch start lock while the fake `gh` reads its named issue.
#[cfg(unix)]
fn concurrent_start_frames(phased: bool) {
    let (repo, _, _) = repo("concurrent-start-budget");
    let tools = support::IssueTools::holding();
    let request = "Document the invoice export format and fix example/project#123";
    let first_command = || {
        let mut command = serve_command(&repo);
        command
            .env("ADLC_NEXT_STEP_TABLE", "planning")
            .env("PATH", tools.path());
        command
    };
    // The first start asks for the relation judge, then starts with its related reply.
    let mut ask_once = first_command().spawn().unwrap();
    let mut input = ask_once.stdin.take().unwrap();
    let mut output = BufReader::new(ask_once.stdout.take().unwrap());
    let (_, refused) = ask(
        &mut input,
        &mut output,
        &judged_start("dispatch", "first-session", request, None),
    );
    drop(input);
    ask_once.wait().unwrap();
    let packet = relation_packet(&refused);
    let mut first = judged_start("first", "first-session", request, Some(&packet));
    first.as_object_mut().unwrap().remove("replyBudget");
    let first = RunningStart::spawn(first_command(), first);
    tools.wait_until_held();

    let mut second_command = serve_command(&repo);
    second_command.env("ADLC_NEXT_STEP_TABLE", "planning");
    let mut request = json!({"id":"second", "session":"second-session", "op":"start", "request":"Add a payment retry", "replyBudget":true});
    if phased {
        request["replyPhases"] = json!(true);
    }
    let second = RunningStart::spawn(second_command, request);
    if phased {
        assert_eq!(
            second.frame(),
            json!({"id":"second", "replyTimeoutMs":20_000, "stage":"git"})
        );
    }
    let wait = second.frame();
    assert_eq!(wait["id"], "second", "{wait}");
    // Each start may need a judge, named-issue read, publication and reply margin.
    let minimum = 2 * (600_000 + 180_000 + 20_000 + 10_000);
    assert!(
        wait["replyTimeoutMs"].as_u64().unwrap() >= minimum,
        "{wait}"
    );
    if phased {
        assert_eq!(wait["stage"], "git", "{wait}");
        assert_eq!(wait.as_object().unwrap().len(), 3, "{wait}");
    } else {
        assert_eq!(wait.as_object().unwrap().len(), 2, "{wait}");
    }
    let early = second.frames.recv_timeout(Duration::from_millis(300));
    assert!(
        matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
        "second start must remain blocked until the first start releases its lock: {early:?}"
    );
    tools.release();
    let first_reply = first.frame();
    assert_eq!(first_reply["ok"], true, "{first_reply}");
    assert!(first_reply["run"].is_string(), "{first_reply}");
    if phased {
        assert_eq!(
            second.frame(),
            json!({"id":"second", "replyTimeoutMs":20_000, "stage":"git"})
        );
        // The hand-off then announces its fetch of origin's default branch.
        let fetch = adlc_core::worktree::FETCH_LIMIT + Duration::from_secs(10);
        assert_eq!(
            second.frame(),
            json!({"id":"second", "replyTimeoutMs":fetch.as_millis(), "stage":"git"})
        );
    }
    // A legacy client must still get only the work frame sent before the wait.
    let reply = second.frame();
    assert_eq!(reply["id"], "second", "{reply}");
    // A different request from another session is separate work: it hands off to its own
    // worktree and leaves the first run alone.
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply.get("run").is_none(), "{reply}");
    assert!(reply["worktree"]["path"].is_string(), "{reply}");
    assert!(
        matches!(
            second.frames.recv_timeout(Duration::from_secs(30)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ),
        "unexpected extra frame"
    );
}

#[cfg(unix)]
#[test]
fn legacy_concurrent_start_waits_then_hands_off() {
    concurrent_start_frames(false);
}

#[cfg(unix)]
#[test]
fn phased_concurrent_start_resets_git_budget_after_waiting() {
    concurrent_start_frames(true);
}

#[cfg(unix)]
#[test]
fn related_legacy_start_also_covers_a_named_issue_read() {
    for github_origin in [false, true] {
        run(
            "Document the invoice export format and fix example/project#123",
            true,
            github_origin,
        );
    }
}
