//! The command line, one process per call.

mod support;

use serde_json::{Value, json};
use std::path::Path;
use support::{BIN, scratch_repo};

/// Runs `adlc-next args` in `repo`; returns the exit code and the parsed reply.
fn run(repo: &Path, args: &[&str]) -> (i32, Value) {
    let out = support::command()
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .args(args)
        .current_dir(repo)
        .output()
        .expect("cannot run adlc-next");
    let code = out.status.code().expect("exit code");
    let text = String::from_utf8_lossy(&out.stdout);
    let reply = serde_json::from_str(text.trim()).unwrap_or(Value::Null);
    (code, reply)
}

#[test]
fn binary_table_starts_with_plan() {
    let repo = scratch_repo("cli-builtin");
    let out = support::command()
        .args(["start", "Export rows"])
        .env_remove("ADLC_NEXT_STEP_TABLE")
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(out.status.success());
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["step"], "plan");
}

#[test]
fn stubs_cannot_finish_a_planning_run() {
    let repo = scratch_repo("cli-table-binding");
    let default = |args: &[&str]| {
        let out = support::command()
            .args(args)
            .env_remove("ADLC_NEXT_STEP_TABLE")
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let started = default(&["start", "Export rows"]);
    let dir = repo.join(format!(
        ".adlc/changes/{}",
        started["run"].as_str().unwrap()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for step in ["stub-one", "stub-two", "stub-three"] {
        std::fs::write(dir.join(format!("{step}.md")), "Synthetic note\n").unwrap();
    }
    let (code, reply) = run(&repo, &["done"]);
    assert_eq!(code, 1, "{reply}");
    assert_eq!(reply["refusal"]["code"], "table-mismatch", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("ADLC_NEXT_STEP_TABLE") && next.contains("builtin"),
        "{reply}"
    );
    assert_eq!(default(&["status"])["step"], "plan");
}

#[test]
fn table_mismatch_is_refused_for_tool_before() {
    let repo = scratch_repo("cli-tool-table-binding");
    let out = support::command()
        .args(["start", "Export rows"])
        .env_remove("ADLC_NEXT_STEP_TABLE")
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(out.status.success());
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        Path::new(BIN),
        &repo,
        &[("ADLC_NEXT_STEP_TABLE", "stubs")],
    )
    .unwrap();
    let reply = serve.ask(&serde_json::json!({
        "id":"table-check", "op":"tool-before", "session":"child", "parentSession":"cli",
        "tool":"write", "args":{"filePath":format!(".adlc/changes/{}/stub-one.md", started["run"].as_str().unwrap()),"content":"Synthetic note"}
    }).to_string(), std::time::Duration::from_secs(30)).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"].as_str().unwrap().contains("step table"),
        "{reply}"
    );
    assert!(
        reply["next"]
            .as_str()
            .unwrap()
            .contains("ADLC_NEXT_STEP_TABLE"),
        "{reply}"
    );
}

#[test]
fn missing_table_binding_is_unknown_not_a_planning_run() {
    let repo = scratch_repo("cli-unknown-run-table");
    let (code, started) = run(&repo, &["start", "Export rows"]);
    assert_eq!(code, 0);
    let dir = repo
        .join(".git/adlc-next/runs")
        .join(started["run"].as_str().unwrap());
    std::fs::remove_file(dir.join("step-table.json")).unwrap();
    for table in ["builtin", "stubs"] {
        for op in ["status", "done"] {
            let out = support::command()
                .arg(op)
                .env("ADLC_NEXT_STEP_TABLE", table)
                .current_dir(&repo)
                .output()
                .unwrap();
            let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(out.status.code(), Some(1), "{reply}");
            assert_eq!(reply["refusal"]["code"], "table-unknown", "{reply}");
            assert!(reply.get("step").is_none(), "{reply}");
            let next = reply["refusal"]["next"].as_str().unwrap();
            assert!(next.contains("start") && next.contains("folder"), "{reply}");
        }
    }
}

#[test]
fn unknown_step_table_exits_2() {
    let out = support::command()
        .current_dir(scratch_repo("cli-unknown-table"))
        .args(["start", "Export rows"])
        .env("ADLC_NEXT_STEP_TABLE", "unknown")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(
        error.contains("builtin") && error.contains("stubs"),
        "{error}"
    );
}

#[test]
fn cli_verbs_round_trip() {
    let repo = scratch_repo("cli-round-trip");

    let (code, started) = run(&repo, &["start", "Keep", "line", "breaks"]);
    assert_eq!(code, 0, "{started}");
    assert_eq!(started["step"], "stub-one");
    assert_eq!(started["position"], serde_json::json!([1, 3]));
    let run_id = started["run"].as_str().unwrap().to_string();

    let (code, next) = run(&repo, &["next"]);
    assert_eq!(code, 0, "{next}");
    assert_eq!(next["run"], run_id.as_str());

    let (code, refused) = run(&repo, &["done"]);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["refusal"]["code"], "not-ready");

    let note = repo.join(format!(".adlc/changes/{run_id}/stub-one.md"));
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    std::fs::write(&note, "done\n").unwrap();
    let (code, advanced) = run(&repo, &["done", "--step", "stub-one"]);
    assert_eq!(code, 0, "{advanced}");
    assert_eq!(advanced["step"], "stub-two");

    let (code, adopted) = run(&repo, &["--session", "cli-2", "next"]);
    assert_eq!(code, 0, "{adopted}");
    let (code, status) = run(&repo, &["--session", "cli-2", "status"]);
    assert_eq!(code, 0, "{status}");
    assert_eq!(status["session"], "cli-2");
    assert_eq!(status["step"], "stub-two");

    let (code, why) = run(&repo, &["why"]);
    assert_eq!(code, 0, "{why}");
    assert!(why["why"].as_str().is_some_and(|s| !s.is_empty()));
    let (code, why) = run(&repo, &["why", "stub-one"]);
    assert_eq!(code, 0, "{why}");
    assert_eq!(why["step"], "stub-one");
    let (code, refused) = run(&repo, &["why", "nope"]);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["refusal"]["code"], "unknown-step");

    let (code, refused) = run(&repo, &["--run", &run_id, "answer", "nope", "some", "text"]);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["refusal"]["code"], "unknown-question");
}

#[test]
fn usage_errors_exit_2() {
    let repo = scratch_repo("cli-usage");
    for args in [&[][..], &["frobnicate"], &["start"], &["answer", "q"]] {
        let out = support::command()
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).trim().is_empty(),
            "usage errors say what to do: {args:?}"
        );
    }
}

#[test]
fn settings_usage_and_missing_value() {
    let out = support::command().arg("--help").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("settings"));
    let out = support::command()
        .args(["settings", "set", "worktree.mode"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn stop_requires_a_terminal_and_keeps_state() {
    let repo = scratch_repo("cli-stop-terminal");
    let (_, started) = run(&repo, &["start", "Add a note"]);
    let dir = repo
        .join(".git/adlc-next/runs")
        .join(started["run"].as_str().unwrap());
    let before = std::fs::read(dir.join("state.json")).unwrap();
    for args in [
        vec!["stop"],
        vec!["stop", "--run", started["run"].as_str().unwrap()],
    ] {
        let (code, reply) = run(&repo, &args);
        assert_eq!(code, 1, "{reply}");
        assert_eq!(reply["refusal"]["code"], "person-stop-required");
        assert_eq!(
            reply["refusal"]["next"],
            "Ask the owner to use the confirm action to stop the run, or run adlc-next stop in a terminal."
        );
        assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
    }
}

#[test]
fn status_why_and_stop_keep_json_for_pipes_and_explicit_flag() {
    let repo = scratch_repo("cli-human-json");
    let (code, started) = run(&repo, &["start", "Add a note"]);
    assert_eq!(code, 0, "{started}");
    let run_id = started["run"].as_str().unwrap();

    let (code, status) = run(&repo, &["status"]);
    let (forced_code, forced_status) = run(&repo, &["status", "--json"]);
    assert_eq!((code, forced_code), (0, 0));
    for key in ["run", "step", "position", "waitingFor", "status"] {
        assert_eq!(status[key], forced_status[key], "{key}");
    }

    for args in [
        vec!["why", "stub-one"],
        vec!["why", "--json", "stub-one"],
        vec!["why", "stub-one", "--json"],
    ] {
        let (code, why) = run(&repo, &args);
        assert_eq!(code, 0, "{args:?}: {why}");
        assert_eq!(why["step"], "stub-one");
        assert!(why["why"].is_string());
    }

    let (code, refusal) = run(&repo, &["stop", "--run", run_id]);
    let (forced_code, forced_refusal) = run(&repo, &["stop", "--json", "--run", run_id]);
    assert_eq!((code, forced_code), (1, 1));
    assert_eq!(refusal, forced_refusal);
    assert_eq!(refusal["refusal"]["code"], "person-stop-required");
}

#[cfg(unix)]
fn terminal_output(mut command: std::process::Command) -> std::process::Output {
    use std::process::Stdio;

    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep stdin open so script does not echo EOF into the terminal output.
    let stdin = child.stdin.take().unwrap();
    let output = child.wait_with_output().unwrap();
    drop(stdin);
    output
}

#[cfg(unix)]
#[test]
fn explicit_json_is_json_on_a_terminal() {
    use std::process::Command;

    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: terminal check needs script installed");
        return;
    }
    let repo = scratch_repo("cli-human-terminal-json");
    assert_eq!(run(&repo, &["start", "Add a note"]).0, 0);
    for args in [
        "status --json",
        "why --json stub-one",
        "why --json no-such-step",
    ] {
        let mut command = adlc_conformance::core::isolated_command("script");
        if cfg!(target_os = "macos") {
            command.args(["-q", "/dev/null", support::BIN]);
            command.args(args.split_whitespace());
        } else {
            let invocation = format!("'{}' {args}", support::BIN.replace('\'', "'\\''"));
            command.args(["-q", "-e", "-c", &invocation, "/dev/null"]);
        }
        command
            .current_dir(&repo)
            .env("ADLC_NEXT_STEP_TABLE", "stubs")
            .env("ADLC_NEXT_REPOS", "")
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "C.UTF-8");
        let output = terminal_output(command);
        let text = String::from_utf8_lossy(&output.stdout);
        let reply: Value = serde_json::from_str(text.trim()).expect("terminal output is JSON");
        assert_eq!(reply["ok"], !args.contains("no-such-step"), "{text}");
        assert!(!text.contains('\u{1b}'), "{text:?}");
    }
}

#[cfg(unix)]
#[test]
fn status_and_why_are_readable_on_a_terminal() {
    use std::process::Command;

    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: terminal check needs script installed");
        return;
    }
    let repo = scratch_repo("cli-human-terminal");
    let (_, started) = run(&repo, &["start", "Add a note"]);
    let run_id = started["run"].as_str().unwrap();
    for args in ["status", "why stub-one", "why no-such-step", "done"] {
        let mut command = adlc_conformance::core::isolated_command("script");
        if cfg!(target_os = "macos") {
            command.args(["-q", "/dev/null", support::BIN]);
            command.args(args.split_whitespace());
        } else {
            let invocation = format!("'{}' {args}", support::BIN.replace('\'', "'\\''"));
            command.args(["-q", "-e", "-c", &invocation, "/dev/null"]);
        }
        command
            .current_dir(&repo)
            .env("ADLC_NEXT_STEP_TABLE", "stubs")
            .env("ADLC_NEXT_REPOS", "")
            .env("TERM", "dumb")
            .env("LC_ALL", "C.UTF-8")
            .env("NO_COLOR", "1");
        let output = terminal_output(command);
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(!text.contains('\u{1b}'), "{text:?}");
        if args == "done" {
            // Agent verbs take no --json, so their refusals stay JSON on a terminal.
            let reply: Value = serde_json::from_str(text.trim()).expect("done stays JSON");
            assert_eq!(reply["ok"], false, "{text}");
            continue;
        }
        assert!(
            serde_json::from_str::<Value>(text.trim()).is_err(),
            "{text}"
        );
        if args == "status" {
            assert!(text.contains(run_id), "{text}");
        } else if args.contains("no-such-step") {
            assert!(text.contains("Next:"), "{text}");
        } else {
            assert!(text.contains("stub-one"), "{text}");
        }
    }
}

#[test]
fn stop_extra_arguments_are_usage_errors_and_help_lists_stop() {
    let repo = scratch_repo("cli-stop-usage");
    for args in [
        vec!["stop", "extra"],
        vec!["stop", "--run"],
        vec!["stop", "--run", "id", "extra"],
    ] {
        assert_eq!(run(&repo, &args).0, 2, "{args:?}");
    }
    let out = support::command()
        .arg("--help")
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("stop [--run ID]"));
}

#[test]
fn stop_refuses_an_explicit_session_with_a_next_action() {
    let repo = scratch_repo("cli-stop-session");
    for session in ["cli", "another-session"] {
        let out = support::command()
            .args(["--session", session, "stop"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            error.contains("Run adlc-next stop without --session"),
            "{error}"
        );
    }
}

#[test]
fn version_flag_prints_the_crate_version() {
    for flag in ["-V", "--version"] {
        let out = support::command()
            .arg(flag)
            .current_dir(env!("CARGO_TARGET_TMPDIR"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("adlc-next {}\n", env!("CARGO_PKG_VERSION"))
        );
        assert!(out.stderr.is_empty());
    }
}

fn conformance(area: &str, input: &str) -> Vec<Value> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = support::command()
        .args(["conformance", area])
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn conformance_glob_answers_each_line() {
    let replies = conformance(
        "glob",
        concat!(
            "{\"id\":\"first\",\"pattern\":\"src/**\",\"path\":\"src/main.rs\"}\n",
            "\nnot JSON\n   \n",
            "{\"id\":\"last\",\"pattern\":\"src/*\",\"path\":\"tests/main.rs\"}\n"
        ),
    );
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0], serde_json::json!({"id":"first", "match":true}));
    assert_eq!(replies[1]["id"], Value::Null);
    assert!(replies[1]["error"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(replies[2], serde_json::json!({"id":"last", "match":false}));
}

#[test]
fn conformance_tool_before_answers() {
    let line = include_str!("../../../conformance/vectors/path-rules/tool-before.jsonl")
        .lines()
        .next()
        .unwrap();
    let mut input: Value = serde_json::from_str(line).unwrap();
    let expected = input["expect"].clone();
    for key in ["section", "issue", "note", "expect"] {
        input.as_object_mut().unwrap().remove(key);
    }
    let replies = conformance("tool-before", &format!("{input}\n"));
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["id"], input["id"]);
    assert_eq!(replies[0]["decision"], expected["decision"]);
}

#[test]
fn conformance_usage_errors_exit_2() {
    for args in [&["conformance"][..], &["conformance", "x"]] {
        let out = support::command()
            .args(args)
            .current_dir(env!("CARGO_TARGET_TMPDIR"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains("glob") && error.contains("tool-before"),
            "{error}"
        );
        if args.len() == 2 {
            assert!(
                error.contains(
                    "`x` is not a conformance area. Use `glob` or `tool-before` or `signing` or `local-signature` or `signals` or `statements` or `scrub` or `substitute` or `run-tests` or `mutate`."
                ),
                "{error}"
            );
        }
    }
}

#[test]
fn signing_conformance_vectors_run_through_binary() {
    let text = include_str!("../../../conformance/vectors/signing/identity.jsonl");
    let replies = conformance("signing", text);
    let vectors: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), vectors.len());
    for (reply, vector) in replies.iter().zip(vectors) {
        assert_eq!(reply["id"], vector["id"]);
        assert_eq!(reply["outcome"], vector["expect"]);
    }
}

#[test]
fn local_signature_conformance_vectors_run_through_binary() {
    let text = include_str!("../../../conformance/vectors/signing/local-signature.jsonl");
    let replies = conformance("local-signature", text);
    let vectors: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), vectors.len());
    for (reply, vector) in replies.iter().zip(vectors) {
        assert_eq!(reply["id"], vector["id"]);
        assert_eq!(reply["outcome"], vector["expect"]);
    }
}

#[test]
fn every_conformance_area_has_a_handler() {
    assert_eq!(
        adlc_core::conformance::AREAS,
        &[
            "glob",
            "tool-before",
            "signing",
            "local-signature",
            "signals",
            "statements",
            "scrub",
            "substitute",
            "run-tests",
            "mutate"
        ]
    );
    for area in adlc_core::conformance::AREAS {
        let replies = conformance(area, "{\"id\":\"probe\"}\n");
        assert_eq!(replies.len(), 1, "{area}");
        assert_eq!(replies[0]["id"], "probe", "{area}");
    }
    let error = adlc_core::conformance::run("x", &b""[..], Vec::new()).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(
        error.to_string(),
        "`x` is not a conformance area. Use `glob` or `tool-before` or `signing` or `local-signature` or `signals` or `statements` or `scrub` or `substitute` or `run-tests` or `mutate`."
    );
}

#[test]
fn statements_conformance_vectors_run_through_binary() {
    let text = include_str!("../../../conformance/vectors/evidence/statements.jsonl");
    let replies = conformance("statements", text);
    let vectors: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), vectors.len());
    for (reply, vector) in replies.iter().zip(vectors) {
        assert_eq!(reply["id"], vector["id"]);
        assert_eq!(reply["outcome"], vector["expect"], "{}", vector["id"]);
    }
}

#[test]
fn scrub_conformance_vectors_run_through_binary() {
    let vectors: Vec<Value> = include_str!("../../../conformance/vectors/evidence/scrub.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let inputs = vectors
        .iter()
        .map(|vector| {
            let join = |key: &str| {
                vector[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|part| part.as_str().unwrap())
                    .collect::<String>()
            };
            let known: Vec<String> = vector["known"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|parts| {
                    parts
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|p| p.as_str().unwrap())
                        .collect()
                })
                .collect();
            json!({"id":vector["id"], "text":join("input"), "known":known}).to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let replies = conformance("scrub", &format!("{inputs}\n"));
    assert_eq!(replies.len(), vectors.len());
    for (reply, vector) in replies.iter().zip(vectors) {
        let expected: String = vector["output"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap())
            .collect();
        assert_eq!(reply["id"], vector["id"]);
        assert_eq!(reply["text"], expected, "{}", vector["id"]);
        assert_eq!(reply["again"], expected, "{}", vector["id"]);
    }
}
