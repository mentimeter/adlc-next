//! `adlc-next serve` as a process: ids, ok, refusals, bad input.

use crate::support;

use adlc_conformance::core;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use support::model::assert_refusal;
use support::{BIN, scratch_repo};

const TIMEOUT: Duration = Duration::from_secs(30);

#[test]
fn approve_announces_a_work_budget_before_its_final_reply() {
    let repo = scratch_repo("serve-approve-budget");
    let engine = adlc::engine::Engine::new(repo.path.clone(), adlc::steps::planning());
    let request = json!({"id":"approve","session":"s-1","op":"approve","question":"approval-example","reply":"Looks good","replyBudget":true});
    let mut output = Vec::new();
    adlc::serve::serve(&engine, format!("{request}\n").as_bytes(), &mut output).unwrap();
    let frames: Vec<Value> = std::str::from_utf8(&output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_eq!(frames[0], json!({"id":"approve","replyTimeoutMs":600000}));
    assert_eq!(frames[1]["id"], "approve");
    assert_refusal(&frames[1], "no-run");
}

#[cfg(unix)]
#[test]
fn done_sends_heartbeats_only_when_asked() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let repo = scratch_repo("serve-done-heartbeat");
    let child = support::command()
        .arg("serve")
        .current_dir(&repo.path)
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("ADLC_NEXT_TEST_LIMITS", "heartbeat=20")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut child = ChildGuard(child);
    let mut input = child.0.stdin.take().unwrap();
    let mut output = BufReader::new(child.0.stdout.take().unwrap());
    fn send(input: &mut impl Write, request: &Value) {
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
    }
    fn receive(output: &mut impl BufRead) -> Value {
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(line.trim()).unwrap()
    }
    send(
        &mut input,
        &json!({"id":"start","session":"s-1","op":"start","request":"Add a note"}),
    );
    let started = receive(&mut output);
    assert_eq!(started["ok"], true, "{started}");
    let folder = started["folder"].as_str().unwrap();
    let notes = repo.path.join(".adlc/changes").join(folder);
    std::fs::create_dir_all(&notes).unwrap();
    let note = notes.join("stub-one.md");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&note)
            .status()
            .unwrap()
            .success()
    );

    writeln!(
        input,
        "{}",
        json!({"id":"d-1","session":"s-1","op":"done","replyHeartbeat":true})
    )
    .unwrap();
    input.flush().unwrap();
    let mut heartbeats = 0;
    loop {
        let value = receive(&mut output);
        if value.get("heartbeat") == Some(&json!(true)) {
            assert_eq!(value, json!({"id":"d-1","heartbeat":true}));
            heartbeats += 1;
            if heartbeats == 2 {
                std::fs::write(&note, "done\n").unwrap();
            }
            continue;
        }
        assert_eq!(value["id"], "d-1", "{value}");
        assert_eq!(value["ok"], true, "{value}");
        assert_eq!(value["step"], "stub-two", "{value}");
        assert!(heartbeats >= 2, "no heartbeat before the reply: {value}");
        break;
    }

    let note = notes.join("stub-two.md");
    std::fs::write(&note, "done\n").unwrap();
    send(&mut input, &json!({"id":"d-2","session":"s-1","op":"done"}));
    let reply = receive(&mut output);
    assert!(reply.get("heartbeat").is_none(), "{reply}");
    assert_eq!(reply["id"], "d-2", "{reply}");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "stub-three", "{reply}");
}

#[test]
fn serve_echoes_id_and_ok() {
    let repo = scratch_repo("serve-echo");
    let inputs = [
        json!({ "id": "a-1", "session": "s-1", "op": "next" }),
        json!({ "id": 7, "session": "s-1", "op": "status" }),
        json!({ "id": "a-3", "session": "s-1", "op": "start", "request": "Do a thing" }),
    ];
    let replies = core::run_jsonl(Path::new(BIN), &["serve"], Some(&repo), &inputs, TIMEOUT)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(replies.len(), 3);
    for (input, reply) in inputs.iter().zip(&replies) {
        assert_eq!(reply["id"], input["id"], "{reply}");
        assert!(reply["ok"].is_boolean(), "{reply}");
    }
    assert_eq!(replies[0]["ok"], false, "no run yet");
    assert_eq!(replies[2]["ok"], true, "{}", replies[2]);
}

fn ask(serve: &mut core::Serve, line: &str) -> Value {
    serve.ask(line, TIMEOUT).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn bad_json_gets_null_id_and_serve_keeps_going() {
    let repo = scratch_repo("serve-bad-json");
    let mut serve = core::Serve::start(Path::new(BIN), &repo).unwrap();
    let reply = ask(&mut serve, "{not json");
    assert!(reply["id"].is_null(), "{reply}");
    assert_refusal(&reply, "bad-json");
    let reply = ask(&mut serve, "[1, 2]");
    assert!(reply["id"].is_null(), "{reply}");
    assert_refusal(&reply, "bad-request");
    let reply = ask(
        &mut serve,
        r#"{"id":"b-2","session":"s-1","op":"start","request":"Still alive"}"#,
    );
    assert_eq!(reply["id"], "b-2");
    assert_eq!(reply["ok"], true, "{reply}");
}

#[test]
fn unknown_and_missing_op_list_every_op() {
    let repo = scratch_repo("serve-every-op");
    let mut serve = core::Serve::start(Path::new(BIN), &repo).unwrap();
    for (line, code) in [
        (
            r#"{"id":"unknown","session":"s-1","op":"no-such-op"}"#,
            "unknown-op",
        ),
        (r#"{"id":"missing","session":"s-1"}"#, "bad-request"),
    ] {
        let reply = ask(&mut serve, line);
        assert_refusal(&reply, code);
        let next = reply["refusal"]["next"].as_str().unwrap();
        for op in [
            "start",
            "next",
            "done",
            "answer",
            "approve",
            "confirm",
            "status",
            "why",
            "tool-before",
            "command",
            "turn-ended",
        ] {
            assert!(next.contains(op), "missing {op}: {next}");
        }
    }
}

#[test]
fn missing_session_is_refused() {
    let repo = scratch_repo("serve-no-session");
    let mut serve = core::Serve::start(Path::new(BIN), &repo).unwrap();
    let reply = ask(&mut serve, r#"{"id":"m-1","op":"next"}"#);
    assert_eq!(reply["id"], "m-1");
    assert_refusal(&reply, "bad-request");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("session")
    );
}

/// Serve stops when its harness session ends: when its input closes, and when the process
/// that started it ends while another process keeps the input open. It also stops when an
/// install replaced its executable file, or when its working folder was removed and made again:
/// it refuses the next request unhandled with `core-replaced`, then exits 0. Each row starts serve, waits for one reply, ends the
/// session, and waits for serve to close its output.
#[test]
fn serve_exits_when_its_harness_session_ends() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    #[derive(Clone, Copy, PartialEq)]
    enum End {
        InputCloses,
        ParentEnds,
        ExeReplaced,
        FolderRecreated,
    }
    let repo = scratch_repo("serve-session-ends");
    let rows = [
        ("input closes", End::InputCloses),
        ("parent ends", End::ParentEnds),
        ("executable replaced", End::ExeReplaced),
        ("working folder made again", End::FolderRecreated),
    ];
    for (name, end) in rows {
        if end != End::InputCloses && cfg!(not(unix)) {
            continue;
        }
        let serve = support::command();
        // The replaced row runs its own link to the binary, so the test can rename a file onto it.
        let folder =
            (end == End::ExeReplaced).then(|| adlc_conformance::target_scratch!("serve-replaced"));
        let exe = folder.as_ref().map(|folder| folder.path.join("adlc-next"));
        let mut command = match end {
            End::ParentEnds => {
                // The parent shell gives serve its own input. The test keeps the write end
                // open, so only the end of the parent can stop serve.
                let mut shell = std::process::Command::new("sh");
                shell.args([
                    "-c",
                    r#"exec 3<&0; "$0" serve <&3 3<&- & echo "$!"; wait"#,
                    BIN,
                ]);
                for (key, value) in serve.get_envs() {
                    match value {
                        Some(value) => shell.env(key, value),
                        None => shell.env_remove(key),
                    };
                }
                shell
            }
            End::ExeReplaced => {
                let exe = exe.as_ref().unwrap();
                adlc_conformance::fixture::link_or_copy(Path::new(BIN), exe).unwrap();
                let mut linked = std::process::Command::new(exe);
                for (key, value) in serve.get_envs() {
                    match value {
                        Some(value) => linked.env(key, value),
                        None => linked.env_remove(key),
                    };
                }
                linked.arg("serve");
                linked
            }
            End::InputCloses | End::FolderRecreated => {
                let mut serve = serve;
                serve.arg("serve");
                serve
            }
        };
        // The recreated row removes its folder, so it runs in a repository of its own.
        let own = (end == End::FolderRecreated).then(|| scratch_repo("serve-folder-recreated"));
        let cwd: &Path = own
            .as_ref()
            .map_or(repo.path.as_path(), |own| own.path.as_path());
        let mut child = command
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        let serve_pid = if end == End::ParentEnds {
            output.read_line(&mut line).unwrap();
            line.trim().to_owned()
        } else {
            child.id().to_string()
        };
        // One reply shows that serve runs, so it watches the right parent.
        writeln!(input, r#"{{"id":"up","session":"s-1","op":"status"}}"#).unwrap();
        line.clear();
        output.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], "up", "{name}: {reply}");

        let kept_input = match end {
            End::ParentEnds => {
                child.kill().unwrap();
                Some(input)
            }
            End::InputCloses => {
                drop(input);
                None
            }
            End::ExeReplaced => {
                // An install writes a new file beside the old one and renames it into place.
                let exe = exe.as_ref().unwrap();
                let new = exe.with_extension("new");
                std::fs::write(&new, "a new core").unwrap();
                std::fs::rename(&new, exe).unwrap();
                writeln!(input, r#"{{"id":"after","session":"s-1","op":"status"}}"#).unwrap();
                // Serve stops after it refuses "after", so it may close its input before this write.
                // A broken pipe means it stopped; the replies below still must hold only "after".
                let _ = writeln!(input, r#"{{"id":"later","session":"s-1","op":"status"}}"#);
                Some(input)
            }
            End::FolderRecreated => {
                // A harness that sets a worktree up again removes the folder and makes it at the same path.
                std::fs::remove_dir_all(cwd).unwrap();
                std::fs::create_dir(cwd).unwrap();
                support::init_repo(cwd);
                writeln!(input, r#"{{"id":"after","session":"s-1","op":"status"}}"#).unwrap();
                let _ = writeln!(input, r#"{{"id":"later","session":"s-1","op":"status"}}"#);
                Some(input)
            }
        };
        let (done, closed) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut rest = Vec::new();
            let _ = std::io::Read::read_to_end(&mut output, &mut rest);
            let _ = done.send(rest);
        });
        let closed = closed.recv_timeout(TIMEOUT);
        if closed.is_err() {
            let _ = std::process::Command::new("kill").arg(&serve_pid).status();
        }
        drop(kept_input);
        let status = child.wait();
        let rest = closed.unwrap_or_else(|_| {
            panic!("{name}: serve {serve_pid} still ran {TIMEOUT:?} after its session ended")
        });
        let rest = String::from_utf8_lossy(&rest);
        if matches!(end, End::ExeReplaced | End::FolderRecreated) {
            let replies: Vec<Value> = rest
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(replies.len(), 1, "{name}: {rest}");
            assert_eq!(replies[0]["id"], "after", "{name}: {rest}");
            assert_refusal(&replies[0], "core-replaced");
            assert!(status.unwrap().success(), "{name}");
        } else {
            assert!(rest.is_empty(), "{name}: {rest}");
        }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    replaced_before_serve_records_its_identity();
}

// Hold the dynamic loader after it mapped the old executable, but before Rust starts.
// This makes replacement before ExeIdentity::record deterministic.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn replaced_before_serve_records_its_identity() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let repo = scratch_repo("serve-replaced-at-launch");
    let folder = adlc_conformance::target_scratch!("serve-launch-gate");
    let exe = folder.path.join("adlc-next");
    let gate = folder.path.join("gate");
    let ready = folder.path.join("ready");
    let source = folder.path.join("gate.c");
    let library = folder.path.join("gate.so");
    std::fs::copy(BIN, &exe).unwrap();
    std::fs::write(
        &source,
        r#"
#include <fcntl.h>
#include <stdlib.h>
#include <unistd.h>
__attribute__((constructor)) static void pause_before_main(void) {
    unsetenv("LD_PRELOAD");
    int ready = open(getenv("ADLC_TEST_READY"), O_CREAT | O_WRONLY, 0600);
    if (ready >= 0) close(ready);
    int gate = open(getenv("ADLC_TEST_GATE"), O_RDONLY);
    if (gate >= 0) { char byte; (void)read(gate, &byte, 1); close(gate); }
}
"#,
    )
    .unwrap();
    assert!(
        Command::new("cc")
            .args(["-shared", "-fPIC", "-o"])
            .arg(&library)
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("mkfifo")
            .arg(&gate)
            .status()
            .unwrap()
            .success()
    );
    let template = support::command();
    let mut command = Command::new(&exe);
    for (key, value) in template.get_envs() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    let mut child = command
        .arg("serve")
        .current_dir(&repo)
        .env("LD_PRELOAD", &library)
        .env("ADLC_TEST_GATE", &gate)
        .env("ADLC_TEST_READY", &ready)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + TIMEOUT;
    while !ready.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    if !ready.exists() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("the dynamic loader did not reach the launch gate");
    }
    let new = folder.path.join("new");
    std::fs::write(&new, "replacement").unwrap();
    std::fs::rename(&new, &exe).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&gate)
        .unwrap()
        .write_all(b"x")
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(
        input,
        r#"{{"id":"launch","session":"s-1","op":"start","request":"Change a file"}}"#
    )
    .unwrap();
    drop(input);
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let result = output.read_line(&mut line).map(|_| line);
        let _ = sent.send(result);
    });
    let line = match received.recv_timeout(TIMEOUT) {
        Ok(result) => result.unwrap(),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("serve did not answer after the launch gate: {error}");
        }
    };
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], "launch", "{reply}");
    assert_refusal(&reply, "core-replaced");
    assert!(child.wait().unwrap().success());
    assert!(!repo.join(".git/adlc-next/runs").exists());
}
