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
    let engine = adlc_core::engine::Engine::new(repo.path.clone(), adlc_core::steps::planning());
    let request = json!({"id":"approve","session":"s-1","op":"approve","question":"approval-example","reply":"Looks good","replyBudget":true});
    let mut output = Vec::new();
    adlc_core::serve::serve(&engine, format!("{request}\n").as_bytes(), &mut output).unwrap();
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
/// install replaced its executable file: it refuses the next request unhandled with
/// `core-replaced`, then exits 0. Each row starts serve, waits for one reply, ends the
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
    }
    let repo = scratch_repo("serve-session-ends");
    let rows = [
        ("input closes", End::InputCloses),
        ("parent ends", End::ParentEnds),
        ("executable replaced", End::ExeReplaced),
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
            End::InputCloses => {
                let mut serve = serve;
                serve.arg("serve");
                serve
            }
        };
        let mut child = command
            .current_dir(&repo)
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
                writeln!(input, r#"{{"id":"later","session":"s-1","op":"status"}}"#).unwrap();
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
        if end == End::ExeReplaced {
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
}
