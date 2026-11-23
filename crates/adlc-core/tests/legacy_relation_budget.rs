//! Legacy serve budgets when a related request needs both kinds of judgment.
mod support;

use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

const REQUEST: &str = "Document the invoice export format";
// The default judge has a 145 s window. The reply has a further 10 s margin.
const TWO_JUDGMENTS_MS: u64 = 2 * 145_000 + 10_000;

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

fn repo(label: &str) -> (PathBuf, String, String) {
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

fn response(answers: Value) -> Response {
    Response::json(
        200,
        json!({
            "id": "fixture-id", "model": "acme/endpoint", "provider": "fixture",
            "answers": answers, "usage": {"input_tokens": 17, "output_tokens": 3}
        }),
    )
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

fn run(request: &str, named_issue: bool) {
    let (repo, base, head) = repo("legacy-relation-budget");
    let judge = Stub::start(vec![
        response(json!({
            "related": {"type":"noul", "noul":0.95},
            "unrelated": {"type":"noul", "noul":0.05}
        })),
        response(if named_issue {
            json!({"s0": {"type":"noul", "noul":0.1}})
        } else {
            json!({"s0": {"type":"noul", "noul":0.1}, "s1": {"type":"noul", "noul":0.1}})
        }),
    ]);
    let key = ["synthetic", "judge", &std::process::id().to_string()].join("-");
    let mut command = serve_command(&repo);
    command
        .env("ADLC_JUDGE_URL", judge.url())
        .env("ADLC_JUDGE_API_KEY", key);
    #[cfg(unix)]
    let tools = named_issue.then(|| IssueTools::new(&repo));
    #[cfg(unix)]
    if let Some(tools) = &tools {
        command.env("PATH", &tools.0);
    }
    let mut child = command.spawn().unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"id":"legacy", "session":"budget-test", "op":"start", "request":request, "replyBudget":true})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let frames: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(frames.len(), 2, "{frames:?}");
    let work = &frames[0];
    assert_eq!(work.as_object().unwrap().len(), 2, "{frames:?}");
    assert_eq!(work["id"], "legacy");
    let minimum = TWO_JUDGMENTS_MS + if named_issue { 20_000 } else { 0 };
    assert!(
        work["replyTimeoutMs"].as_u64().unwrap() >= minimum,
        "{frames:?}"
    );
    let final_reply = &frames[1];
    assert_eq!(final_reply["id"], "legacy");
    assert_eq!(final_reply["ok"], true, "{frames:?}");
    assert_eq!(final_reply["step"], "plan", "{frames:?}");
    let run = final_reply["run"].as_str().expect("run id");
    let run_dir = repo.join(".git/adlc-next/runs").join(run);
    let state: Value =
        serde_json::from_slice(&std::fs::read(run_dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["request"], request);
    assert_eq!(state["existingWork"]["base"], base);
    assert_eq!(state["existingWork"]["head"], head);
    assert_eq!(state["existingWork"]["intent"]["source"], "request");
    let saved_signals: Value =
        serde_json::from_slice(&std::fs::read(run_dir.join("signals.json")).unwrap()).unwrap();
    let saved_signals = saved_signals["signals"].as_array().unwrap();
    assert_eq!(saved_signals.len(), 1, "{saved_signals:?}");
    assert_eq!(saved_signals[0]["id"], "existing-work");
    if named_issue {
        assert!(
            std::fs::read_to_string(run_dir.join("issue.md"))
                .unwrap()
                .contains("Synthetic issue")
        );
    }

    let calls = judge.requests();
    assert_eq!(calls.len(), 2);
    let relation: Value = serde_json::from_str(&calls[0].body).unwrap();
    let signals: Value = serde_json::from_str(&calls[1].body).unwrap();
    assert_eq!(calls[0].path, "/v1/systemone");
    assert!(relation["questions"]["related"].is_object(), "{relation}");
    assert!(relation["questions"]["unrelated"].is_object(), "{relation}");
    assert_eq!(calls[1].path, "/v1/systemone");
    assert!(signals["questions"]["s0"].is_object(), "{signals}");
    assert_eq!(
        signals["questions"].as_object().unwrap().len(),
        if named_issue { 1 } else { 2 },
        "{signals}"
    );
}

#[cfg(unix)]
struct IssueTools(PathBuf);

#[cfg(unix)]
impl Drop for IssueTools {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
impl IssueTools {
    fn new(repo: &Path) -> Self {
        use std::os::unix::fs::{PermissionsExt, symlink};

        // Only these tools are on PATH, so a failed fixture lookup cannot run a real gh.
        let dir = std::env::temp_dir().join(format!(
            "{}.tools",
            repo.file_name().unwrap().to_string_lossy()
        ));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        for name in ["git", "curl"] {
            let path = std::iter::once(PathBuf::from("/usr/bin").join(name))
                .chain(
                    std::env::split_paths(&std::env::var_os("PATH").unwrap())
                        .map(|dir| dir.join(name)),
                )
                .find(|path| path.is_file())
                .unwrap();
            symlink(path.canonicalize().unwrap(), dir.join(name)).unwrap();
        }
        support::write_executable(
            &dir.join("gh"),
            "#!/bin/sh\nprintf '%s\\n' '{\"number\":123,\"title\":\"Synthetic issue\",\"url\":\"https://github.com/example/project/issues/123\",\"body\":\"A note\",\"comments\":[]}'\n",
            0o755,
        );
        Self(dir)
    }
}

#[test]
fn related_legacy_start_covers_relation_and_signal_judgments_in_one_frame() {
    run(REQUEST, false);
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
    assert!(question.starts_with("existing-work-choice-"), "{pending}");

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
    assert_eq!(state["existingWork"]["base"], base);
    assert_eq!(state["existingWork"]["head"], head);
    assert_eq!(state["existingWork"]["intent"]["source"], "request");
    let local = adlc_evidence::local_refs(&repo, run).unwrap();
    assert!(!local.is_empty(), "the resumed start must create evidence");
    assert_eq!(adlc_evidence::local_refs(&remote, run).unwrap(), local);
}

#[test]
fn legacy_answer_resumes_start_with_one_unmarked_frame_and_publishes() {
    answer_resumes_start_with_one_unmarked_frame_and_publishes(false);
}

#[test]
fn phased_adapter_answer_still_uses_one_unmarked_frame_and_publishes() {
    answer_resumes_start_with_one_unmarked_frame_and_publishes(true);
}

// Keep each serve process alive while its output is read on a separate thread.
// Killing it on drop also releases any branch lock after a failed assertion.
struct RunningStart {
    child: Child,
    frames: Receiver<Value>,
}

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

fn concurrent_start_frames(phased: bool, first_related: bool) {
    let (repo, _, _) = repo("concurrent-start-budget");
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
        if release_rx.recv_timeout(Duration::from_secs(30)).is_err() {
            return;
        }
        let probability = if first_related { 0.95 } else { 0.5 };
        let body = json!({
            "id":"fixture-id", "model":"acme/endpoint", "provider":"fixture",
            "answers": {
                "related":{"type":"noul", "noul":probability},
                "unrelated":{"type":"noul", "noul":1.0 - probability}
            },
            "usage":{"input_tokens":17, "output_tokens":3}
        })
        .to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(), body
        )
        .unwrap();
    });

    let key = ["synthetic", "judge", &std::process::id().to_string()].join("-");
    let mut first_command = serve_command(&repo);
    first_command
        .env("ADLC_NEXT_STEP_TABLE", "planning")
        .env("ADLC_JUDGE_URL", &url)
        .env("ADLC_JUDGE_API_KEY", &key);
    let first = RunningStart::spawn(
        first_command,
        json!({"id":"first", "session":"first-session", "op":"start", "request":REQUEST}),
    );
    let (line, request) = arrived_rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(line, "POST /v1/systemone HTTP/1.1");
    assert!(request["questions"]["related"].is_object(), "{request}");
    assert!(request["questions"]["unrelated"].is_object(), "{request}");

    let second_judge = Stub::start(vec![response(json!({
        "related":{"type":"noul", "noul":0.95},
        "unrelated":{"type":"noul", "noul":0.05}
    }))]);
    let mut second_command = serve_command(&repo);
    second_command
        .env("ADLC_NEXT_STEP_TABLE", "planning")
        .env("ADLC_JUDGE_URL", second_judge.url())
        .env("ADLC_JUDGE_API_KEY", &key);
    let second_request = if first_related {
        "Add a payment retry"
    } else {
        REQUEST
    };
    let mut request = json!({"id":"second", "session":"second-session", "op":"start", "request":second_request, "replyBudget":true});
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
    assert!(
        matches!(
            second.frames.recv_timeout(Duration::from_millis(300)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "second start must remain blocked until the first judge is released"
    );
    release_tx.send(()).unwrap();
    server.join().unwrap();
    let first_reply = first.frame();
    assert_eq!(first_reply["ok"], true, "{first_reply}");
    if first_related {
        assert!(first_reply["run"].is_string(), "{first_reply}");
    } else {
        assert!(first_reply["run"].is_null(), "{first_reply}");
        assert!(
            first_reply["questions"][0]["id"].is_string(),
            "{first_reply}"
        );
    }
    if phased {
        assert_eq!(
            second.frame(),
            json!({"id":"second", "replyTimeoutMs":20_000, "stage":"git"})
        );
    }
    // When the first request was unclear, the second must do its own judge call.
    // A legacy client must still get only the work frame sent before the wait.
    let reply = second.frame();
    assert_eq!(reply["id"], "second", "{reply}");
    if first_related {
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["refusal"]["code"], "run-open", "{reply}");
        assert!(second_judge.requests().is_empty());
    } else {
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["step"], "plan", "{reply}");
        assert!(reply["run"].is_string(), "{reply}");
        let calls = second_judge.requests();
        assert_eq!(calls.len(), 1);
        let judged: Value = serde_json::from_str(&calls[0].body).unwrap();
        assert!(judged["questions"]["related"].is_object(), "{judged}");
    }
    assert!(
        matches!(
            second.frames.recv_timeout(Duration::from_secs(30)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ),
        "unexpected extra frame"
    );
}

#[test]
fn legacy_concurrent_start_waits_then_reports_run_open() {
    concurrent_start_frames(false, true);
}

#[test]
fn legacy_concurrent_start_keeps_one_budget_when_it_then_judges() {
    concurrent_start_frames(false, false);
}

#[test]
fn phased_concurrent_start_resets_git_budget_after_waiting() {
    concurrent_start_frames(true, true);
}

#[cfg(unix)]
#[test]
fn related_legacy_start_also_covers_a_named_issue_read() {
    run(
        "Document the invoice export format and fix example/project#123",
        true,
    );
}
