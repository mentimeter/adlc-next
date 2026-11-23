//! Legacy serve budgets when a related request needs both kinds of judgment.
mod support;

use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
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

#[cfg(unix)]
#[test]
fn related_legacy_start_also_covers_a_named_issue_read() {
    run(
        "Document the invoice export format and fix example/project#123",
        true,
    );
}
