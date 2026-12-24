//! The command line, one process per call.

use crate::support;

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
        adlc_evidence::run_folder::name(started["run"].as_str().unwrap(), None)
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

/// A run under another step table blocks a call that may write and lets a call that only
/// reads through, with a warning (contract section 8, "A run under another step table").
#[test]
fn tool_before_under_a_mismatched_step_table_allows_only_reads() {
    let repo = scratch_repo("cli-tool-table-binding");
    let out = support::command()
        .args(["start", "Export rows"])
        .env_remove("ADLC_NEXT_STEP_TABLE")
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(out.status.success());
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    std::fs::write(repo.join("README.md"), "Synthetic note\n").unwrap();
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        Path::new(BIN),
        &repo,
        &[("ADLC_NEXT_STEP_TABLE", "stubs")],
    )
    .unwrap();
    let folder = adlc_evidence::run_folder::name(started["run"].as_str().unwrap(), None);
    let stub = format!(".adlc/changes/{folder}/stub-one.md");
    let rows = [
        (
            "write-denied",
            "write",
            json!({"filePath": stub, "content": "Synthetic note"}),
            "deny",
        ),
        (
            "read-allowed",
            "read",
            json!({"filePath": "README.md"}),
            "allow",
        ),
        (
            "grep-allowed",
            "grep",
            json!({"pattern": "Synthetic", "path": "."}),
            "allow",
        ),
        (
            "git-read-allowed",
            "bash",
            json!({"command": "git status"}),
            "allow",
        ),
        (
            "redirect-denied",
            "bash",
            json!({"command": "git log -1 > out.txt"}),
            "deny",
        ),
        (
            "edit-denied",
            "edit",
            json!({"filePath": "README.md", "oldString": "Synthetic", "newString": "Other"}),
            "deny",
        ),
    ];
    // The first row is the write; its reason is the refusal that each allowed call repeats.
    let mut reason = String::new();
    for (name, tool, args, decision) in rows {
        let reply = serve
            .ask(
                &json!({
                    "id": name, "op": "tool-before", "session": "child", "parentSession": "cli",
                    "tool": tool, "args": args
                })
                .to_string(),
                std::time::Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(reply["ok"], true, "{name}: {reply}");
        assert_eq!(reply["decision"], decision, "{name}: {reply}");
        if name == "write-denied" {
            reason = reply["reason"].as_str().unwrap().to_owned();
            assert!(reason.contains("step table"), "{reply}");
            assert!(
                reply["next"]
                    .as_str()
                    .unwrap()
                    .contains("ADLC_NEXT_STEP_TABLE"),
                "{reply}"
            );
        } else if decision == "allow" {
            let warning = reply["warning"].as_str().unwrap_or_default();
            assert!(warning.contains(&reason), "{name}: {reply}");
        }
    }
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

/// `adlc-next update` asks the new build what it does with each open run before it replaces
/// the old one. The answer changes no run (contract §7.1, "Update the core: `adlc-next update`").
#[test]
fn the_new_build_names_what_it_does_with_each_open_run() {
    let repo = scratch_repo("cli-open-runs");
    let (code, started) = run(&repo, &["start", "Export rows"]);
    assert_eq!(code, 0, "{started}");
    let id = started["run"].as_str().unwrap();
    let dir = repo.join(".git/adlc-next/runs").join(id);
    let open_runs = |table: &str| {
        let out = support::command()
            .arg("__open-runs")
            .env("ADLC_NEXT_STEP_TABLE", table)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let recorded = adlc_core::kept_build::sha256_reader(std::fs::File::open(BIN).unwrap()).unwrap();
    // The run records the build that started it: the hash is the one of the binary under test.
    let record: Value =
        serde_json::from_slice(&std::fs::read(dir.join("binary.json")).unwrap()).unwrap();
    assert_eq!(record["sha256"], recorded.as_str(), "{record}");
    let build = record["build"].clone();
    assert_eq!(
        open_runs("stubs"),
        json!([{"run": id, "result": "same", "step": null, "sha256": recorded, "build": build}])
    );
    // A refused run names the build that started it: update tells whether that build is kept.
    let refused = open_runs("builtin");
    assert_eq!(refused[0]["result"], "refuse");
    assert_eq!(refused[0]["sha256"], recorded.as_str());
    // A newer build changed what a passed step binds: the run goes back to it.
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["open"] = json!(1);
    std::fs::write(&path, state.to_string()).unwrap();
    let table = dir.join("step-table.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&table).unwrap()).unwrap();
    saved["binds"]["stub-one"] = json!("different evidence");
    std::fs::write(&table, saved.to_string()).unwrap();
    let before = std::fs::read(&table).unwrap();
    let answer = open_runs("stubs");
    assert_eq!(
        answer,
        json!([{"run": id, "result": "back", "step": "stub-one", "sha256": recorded, "build": build}])
    );
    assert_eq!(std::fs::read(&table).unwrap(), before);
    let none = adlc_core::update_preview::OldBuilds {
        running: &|| None,
        kept: &|_| false,
    };
    let lines = adlc_core::update_preview::warning_lines(&answer, &none);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains(id) && lines[0].contains("`stub-one`"),
        "{lines:?}"
    );
}

/// An update during a run (contract §13, "The kept build"). The old build starts a run. Update
/// keeps the old build, warns about the run, and puts a new build on the installed path. The new
/// build cannot read the run, so each request of it goes to the kept copy, through each way that a
/// request reaches ADLC. A copy that does not have the run's recorded hash runs nothing.
#[cfg(unix)]
#[test]
fn a_run_goes_on_with_the_kept_build_after_an_update() {
    use adlc_core::kept_build;
    use std::os::unix::fs::PermissionsExt;
    let repo = scratch_repo("cli-kept-forward");
    let tools = support::tool_dir("cli-kept-forward");
    // ADLC resolves the paths that it reads and names. On macOS the temporary folder is under
    // `/var`, a link to `/private/var`, so the test uses the resolved folder.
    let folder = tools.path.canonicalize().unwrap();
    let installed = folder.join("adlc-next");
    std::fs::copy(BIN, &installed).unwrap();
    // The new build is the old one with one more byte, so its hash differs. The folder of the
    // binary is the folder of kept builds, so it belongs to this test.
    let new_build = folder.join("adlc-next.new");
    let mut bytes = std::fs::read(BIN).unwrap();
    bytes.push(0);
    std::fs::write(&new_build, bytes).unwrap();
    std::fs::set_permissions(&new_build, std::fs::Permissions::from_mode(0o755)).unwrap();
    let command = |program: &Path| {
        let mut command = adlc_conformance::core::isolated_command(program);
        command.env("ADLC_NEXT_SETTINGS", support::held_settings());
        command.current_dir(&repo);
        command
    };
    let out = command(&installed)
        .args(["start", "Export rows"])
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .output()
        .unwrap();
    let started: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(started["step"], "stub-one", "{started}");
    let id = started["run"].as_str().unwrap().to_owned();
    let folder_name = started["folder"].as_str().unwrap().to_owned();
    let dir = repo.join(".git/adlc-next/runs").join(&id);
    let old_hash = kept_build::sha256_reader(std::fs::File::open(&installed).unwrap()).unwrap();
    let kept_folder = kept_build::folder_beside(&installed);
    let copy = kept_folder.join(&old_hash);

    // Before the update, the old build asks the new build what it does with the run.
    let lines = adlc_core::update_preview::warning_for(
        &new_build,
        Some(&repo),
        &|| Some(old_hash.clone()),
        Some(&kept_folder),
    );
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains(&id) && lines[0].contains("will use the old build"),
        "{lines:?}"
    );
    // A run that another build started, and that no copy keeps, is refused.
    let lines = adlc_core::update_preview::warning_for(
        &new_build,
        Some(&repo),
        &|| Some("0".repeat(64)),
        Some(&kept_folder),
    );
    assert!(
        lines[0].contains("cannot go on with the new build"),
        "{lines:?}"
    );

    // The update keeps the old build, then puts the new build on the installed path.
    let notes = kept_build::keep_replaced(&installed, Some(&repo), adlc_core::worktree::now_secs());
    assert!(notes.is_empty(), "{notes:?}");
    std::fs::rename(&new_build, &installed).unwrap();
    assert!(
        copy.is_file(),
        "the old build is kept at {}",
        copy.display()
    );
    // With the run's own hash, the copy is usable; the run's record is unchanged.
    assert!(kept_build::usable(&kept_folder, &dir).is_ok());

    // Each way that a request reaches ADLC: the new build sends it to the kept copy.
    let note = repo.join(format!(".adlc/changes/{folder_name}/stub-one.md"));
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    std::fs::write(&note, "Synthetic note\n").unwrap();
    let hook_input = json!({
        "session_id": "cli", "hook_event_name": "PreToolUse", "tool_name": "Write",
        "tool_input": {"file_path": note.to_str().unwrap(), "content": "Synthetic note\n"},
        "cwd": repo.to_str().unwrap(),
    })
    .to_string();
    for entry in ["cli", "serve", "hook"] {
        match entry {
            "cli" => {
                let out = command(&installed).arg("next").output().unwrap();
                let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(out.status.code(), Some(0), "{entry}: {reply}");
                assert_eq!(reply["run"], id.as_str(), "{entry}: {reply}");
                assert_eq!(reply["step"], "stub-one", "{entry}: {reply}");
                let stderr = String::from_utf8_lossy(&out.stderr);
                assert!(
                    stderr.contains(&copy.display().to_string()),
                    "{entry}: {stderr}"
                );
            }
            "serve" => {
                let settings = support::held_settings().to_str().unwrap().to_owned();
                let mut serve = adlc_conformance::core::Serve::start_with_env(
                    &installed,
                    &repo,
                    &[("ADLC_NEXT_SETTINGS", settings.as_str())],
                )
                .unwrap();
                let reply = serve
                    .ask(
                        &json!({"id": "1", "session": "cli", "op": "next"}).to_string(),
                        std::time::Duration::from_secs(60),
                    )
                    .unwrap();
                assert_eq!(reply["ok"], true, "{entry}: {reply}");
                assert_eq!(reply["id"], "1", "{entry}: {reply}");
                assert_eq!(reply["step"], "stub-one", "{entry}: {reply}");
                assert_eq!(
                    reply["keptBuild"]["path"],
                    copy.display().to_string().as_str(),
                    "{entry}: {reply}"
                );
            }
            _ => {
                let mut child = command(&installed)
                    .args(["hook", "pre-tool-use"])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap();
                std::io::Write::write_all(&mut child.stdin.take().unwrap(), hook_input.as_bytes())
                    .unwrap();
                let out = child.wait_with_output().unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                // The write is the open step's own file: the copy's guard lets it pass. This build
                // would deny it, because the run's step table is not its own.
                assert_eq!(out.status.code(), Some(0), "{entry}: {stdout}");
                assert!(!stdout.contains("deny"), "{entry}: {stdout}");
            }
        }
    }
    // The run goes on: `done` takes the step and opens the next one, with the copy's rules.
    let out = command(&installed).arg("done").output().unwrap();
    let done: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["step"], "stub-two", "{done}");
    // The new build wrote nothing of its own into the run: its record and table are the old build's.
    let record: Value =
        serde_json::from_slice(&std::fs::read(dir.join("binary.json")).unwrap()).unwrap();
    assert_eq!(record["sha256"], old_hash.as_str(), "{record}");
    let table: Value =
        serde_json::from_slice(&std::fs::read(dir.join("step-table.json")).unwrap()).unwrap();
    assert_eq!(table["name"], "stubs", "{table}");

    // An eval process never runs a kept copy: this build answers, and the copy is not named.
    let eval_config = folder.join("eval.json");
    std::fs::write(&eval_config, json!({"schema": "adlc.eval/1"}).to_string()).unwrap();
    let out = command(&installed)
        .arg("next")
        .env("ADLC_NEXT_EVAL", &eval_config)
        .output()
        .unwrap();
    let refused: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(refused["refusal"]["code"], "eval-mismatch", "{refused}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains(&copy.display().to_string()), "{stderr}");

    // A copy whose bytes are not the run's recorded build runs nothing.
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut changed = std::fs::read(&copy).unwrap();
    changed.push(0);
    std::fs::write(&copy, changed).unwrap();
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o500)).unwrap();
    let out = command(&installed).arg("next").output().unwrap();
    let refused: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(refused["refusal"]["code"], "table-mismatch", "{refused}");
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("does not match the run's record"), "{next}");

    // The MCP server passes a call on the same way. Here the copy has its own bytes again, and the
    // run has no step table at all: this build refuses `table-unknown`, and so does the copy,
    // which is the answer that shows who answered. Claude Code's session-start hook comes first.
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(&copy, std::fs::read(BIN).unwrap()).unwrap();
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o500)).unwrap();
    std::fs::remove_file(dir.join("step-table.json")).unwrap();
    let claude = |mut command: std::process::Command| {
        command
            .env("CLAUDE_PROJECT_DIR", &repo)
            .env("ADLC_NEXT_HARNESS", "claude-code")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        command
    };
    let send = |mut command: std::process::Command, input: String| {
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || {
            let _ = std::io::Write::write_all(&mut stdin, input.as_bytes());
        });
        let output = child.wait_with_output().unwrap();
        writer.join().unwrap();
        output
    };
    let mut start = claude(command(&installed));
    start.args(["hook", "session-start"]);
    let started = send(
        start,
        json!({"session_id": "cli", "hook_event_name": "SessionStart", "source": "startup",
            "cwd": repo.to_str().unwrap()})
        .to_string(),
    );
    assert_eq!(started.status.code(), Some(0), "{started:?}");
    let messages = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"synthetic-client","version":"0"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"adlc_next","arguments":{"session":"cli","action":"status"}}}),
    ];
    let mut server = claude(command(&installed));
    server.arg("mcp");
    let served = send(server, messages.iter().map(|m| format!("{m}\n")).collect());
    let stdout = String::from_utf8_lossy(&served.stdout);
    let call = stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|reply| reply["id"] == 2)
        .unwrap_or_else(|| {
            panic!(
                "no reply: {stdout} {}",
                String::from_utf8_lossy(&served.stderr)
            )
        });
    let text = call["result"]["content"][0]["text"].as_str().unwrap();
    let reply: Value = serde_json::from_str(text).unwrap();
    assert_eq!(reply["refusal"]["code"], "table-unknown", "{reply}");
    assert_eq!(
        reply["keptBuild"]["path"],
        copy.display().to_string().as_str(),
        "{reply}"
    );
}

#[test]
fn unknown_step_table_exits_2() {
    let repo = scratch_repo("cli-unknown-table");
    let out = support::command()
        .current_dir(&repo)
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

    let folder = started["folder"].as_str().unwrap();
    let note = repo.join(format!(".adlc/changes/{folder}/stub-one.md"));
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
    for args in [
        &[][..],
        &["frobnicate"],
        &["start", "--grant"],
        &["start", "--artifacts"],
        &["start", "--diagram"],
        &["start", "--model"],
        &["next", "--set"],
        &["answer", "q"],
        &["answer", "q", "--reply"],
        &["answer", "q", "text", "--reply", "words"],
    ] {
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

/// `start` with no request text is the contract's `start` with no request: it reaches the
/// core, which checks the branch for unchecked commits. A branch with none is refused, not started.
#[test]
fn start_without_a_request_reaches_the_core() {
    let repo = scratch_repo("cli-start-empty");
    for args in [
        &["start"][..],
        &["start", "--grant", "grant-0123456789ab"],
        &["start", "--artifacts", "every"],
        &["start", "--diagram", "every"],
    ] {
        let (code, reply) = run(&repo, args);
        assert_eq!(code, 1, "{args:?}: {reply}");
        assert_eq!(
            reply["refusal"]["code"], "no-retroactive",
            "{args:?}: {reply}"
        );
        assert!(
            reply["refusal"]["next"]
                .as_str()
                .unwrap_or_default()
                .contains("call start with a request"),
            "{args:?}: {reply}"
        );
    }
    assert!(!repo.join(".adlc/changes").exists());
}

#[test]
fn verb_help_exits_before_eval_or_any_action() {
    let repo = scratch_repo("cli-verb-help");
    for verb in ["confirm", "start", "stop", "approve", "update", "settings"] {
        let output = support::command()
            .args([verb, "--help"])
            .env("ADLC_NEXT_EVAL", repo.join("missing-eval.json"))
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(output.status.success(), "{verb}: {output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("Usage: adlc-next"), "{verb}: {text}");
        if verb == "confirm" {
            assert!(text.contains("confirm") && text.contains("tool"), "{text}");
        }
    }
    let output = support::command()
        .args(["confirm", "--help", "extra"])
        .env("ADLC_NEXT_EVAL", repo.join("missing-eval.json"))
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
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
            "When the owner asks in chat to stop the run, call confirm with kind stop and the run id, then relay their go-ahead verbatim in reply, or show the page that it returns. Otherwise the owner runs adlc-next stop in a terminal."
        );
        assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
    }
}

#[test]
fn owner_commands_without_a_terminal_name_the_routes_of_the_harness() {
    let repo = scratch_repo("cli-owner-routes");
    let (_, started) = run(&repo, &["start", "Add a note"]);
    let id = started["run"].as_str().unwrap().to_owned();
    // (command, refusal, text that the next action holds under Claude Code, and under OpenCode).
    let rows: [(Vec<&str>, &str, &str, &str); 5] = [
        (
            vec!["stop", "--run", &id],
            "person-stop-required",
            "action chat-stop",
            "call confirm with kind stop",
        ),
        (
            vec!["move", "--run", &id],
            "person-move-required",
            "in an OpenCode chat",
            "in an OpenCode chat",
        ),
        (
            vec!["resume", "--run", &id],
            "person-resume-required",
            "in an OpenCode chat",
            "in an OpenCode chat",
        ),
        (
            vec!["grant", "--scope", "all", "--expires", "8h"],
            "person-grant-required",
            "in an OpenCode chat",
            "in an OpenCode chat",
        ),
        (
            vec![
                "repin",
                "--run",
                &id,
                "--address",
                "HTTPS_PROXY=http://127.0.0.1:10",
            ],
            "person-repin-required",
            "in an OpenCode chat",
            "in an OpenCode chat",
        ),
    ];
    for (args, code, claude, opencode) in rows {
        for (harness, needle) in [(true, claude), (false, opencode)] {
            let mut command = support::command();
            command
                .env("ADLC_NEXT_STEP_TABLE", "stubs")
                .args(&args)
                .current_dir(&repo);
            if harness {
                command.env("CLAUDECODE", "1");
            }
            let out = command.output().unwrap();
            let reply: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
            assert_eq!(reply["refusal"]["code"], code, "{args:?}: {reply}");
            let next = reply["refusal"]["next"].as_str().unwrap_or_default();
            assert!(next.contains(needle), "{args:?} claude={harness}: {next}");
            // The terminal comes last, and Claude Code is never sent to a confirm action.
            let terminal = next.find("terminal").unwrap_or(usize::MAX);
            assert!(next.find(needle).unwrap() < terminal, "{args:?}: {next}");
            if harness {
                assert!(!next.contains("call confirm"), "{args:?}: {next}");
            }
        }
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

#[test]
fn grant_needs_a_terminal_and_start_refuses_a_missing_grant() {
    let repo = scratch_repo("cli-grant");
    let (code, reply) = run(&repo, &["grant", "--scope", "all", "--expires", "8h"]);
    assert_eq!(code, 1, "{reply}");
    assert_eq!(reply["refusal"]["code"], "person-grant-required");
    let refs = adlc_conformance::test_env::git()
        .args(["for-each-ref", "refs/adlc/grants"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(refs.stdout.is_empty());
    let (code, _) = run(&repo, &["grant", "--expires", "8h"]);
    assert_eq!(code, 2);
    let (code, reply) = run(
        &repo,
        &[
            "start",
            "--grant",
            "grant-0123456789ab",
            "Keep",
            "line",
            "breaks",
        ],
    );
    assert_eq!(code, 1, "{reply}");
    assert_eq!(reply["refusal"]["code"], "grant", "{reply}");
}

/// `start --artifacts` sets the pull request artifacts level of one run; a word that is not a
/// level refuses the start.
#[test]
fn start_sets_the_artifacts_level_of_one_run() {
    let repo = scratch_repo("cli-start-artifacts");
    let (code, refused) = run(&repo, &["start", "--artifacts", "all", "Add a note"]);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["refusal"]["code"], "bad-request", "{refused}");
    assert!(!repo.join(".adlc/changes").exists());
    let (code, refused) = run(&repo, &["start", "--diagram", "all", "Add a note"]);
    assert_eq!(code, 1, "{refused}");
    assert_eq!(refused["refusal"]["code"], "bad-request", "{refused}");
    // The plain CLI reports no modelPerDispatch, so the harness chooses each model. The run
    // still starts with the models config, without a line; only the run log records the drop.
    for args in [
        &["--model", "planner=acme/big"][..],
        &["--model", "big"],
        &["--model", "reviewer.security=acme/big"],
        &[
            "--model",
            "builder=acme/big",
            "--set",
            "models.builder=acme/small",
        ],
    ] {
        let fresh = scratch_repo("cli-start-model");
        let (code, started) = run(&fresh, &[&["start"], args, &["Add a note"]].concat());
        assert_eq!(code, 0, "{args:?}: {started}");
        assert!(
            started.get("settingsChanged").is_none(),
            "{args:?}: {started}"
        );
    }
    assert!(!repo.join(".adlc/changes").exists());
    let (code, started) = run(
        &repo,
        &[
            "start",
            "--artifacts",
            "most",
            "--diagram",
            "complex",
            "Add a note",
        ],
    );
    assert_eq!(code, 0, "{started}");
    let run_id = started["run"].as_str().unwrap();
    let state: serde_json::Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(".git/adlc-next/runs/{run_id}/state.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(state["pullRequestArtifacts"], "most", "{state}");
    assert_eq!(state["planDiagram"], "complex", "{state}");
    // A typed `--set` changes one setting of the run, without a quote. A malformed one is
    // skipped, and a later value of a key replaces the earlier one: settings never stop a run.
    let repo = scratch_repo("cli-start-set");
    let (code, started) = run(
        &repo,
        &[
            "start",
            "--set",
            "pullRequest.draft",
            "--set",
            "pullRequest.draft=false",
            "--set",
            "pullRequest.draft=true",
            "Add a second note",
        ],
    );
    assert_eq!(code, 0, "{started}");
    let run_id = started["run"].as_str().unwrap();
    let state: serde_json::Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(".git/adlc-next/runs/{run_id}/state.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(state["overrides"][0]["key"], "pullRequest.draft", "{state}");
    assert_eq!(state["overrides"][0]["source"], "flag", "{state}");
    assert_eq!(
        started["settingsChanged"].as_array().map(Vec::len),
        Some(1),
        "{started}"
    );
}

#[test]
fn run_selector_resolves_handle_code_folder_and_refuses_ambiguous() {
    let repo = scratch_repo("cli-run-selector");
    let (code, started) = run(
        &repo,
        &["start", "https://linear.app/acme/issue/ABC-12 Export rows"],
    );
    assert_eq!(code, 0, "{started}");
    let first_id = started["run"].as_str().unwrap().to_string();
    let first_folder = started["folder"].as_str().unwrap().to_string();
    let first_code = adlc_evidence::run_folder::code(&first_id).unwrap();
    assert_eq!(started["handle"], "ABC-12", "{started}");
    assert_eq!(first_folder, format!("ABC-12-{first_code}"));

    // A ticket.json title, the handle and the request stay out of the public report.
    let folder = repo.join(".adlc/changes").join(&first_folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("ticket.json"),
        serde_json::json!({"id": first_id, "title": "Readable folder title"}).to_string(),
    )
    .unwrap();

    for selector in [
        first_id.as_str(),
        "ABC-12",
        "abc-12",
        first_code.as_str(),
        first_folder.as_str(),
    ] {
        let out = support::command()
            .args(["report", "--run", selector])
            .current_dir(&repo)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{selector}: {stderr}");
        assert!(stdout.contains(&first_id), "{selector}: {stdout}");
        for hidden in ["Readable folder title", "ABC-12", "Export rows"] {
            assert!(!stdout.contains(hidden), "{selector}: {hidden}\n{stdout}");
        }
    }

    // A second run with the same Linear handle on another branch makes --run ABC-12 ambiguous.
    let switched = adlc_conformance::test_env::git()
        .args(["checkout", "-qb", "second"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(switched.success());
    let (code, second) = run(
        &repo,
        &[
            "start",
            "https://linear.app/acme/issue/ABC-12 Export more rows",
        ],
    );
    assert_eq!(code, 0, "{second}");
    let second_id = second["run"].as_str().unwrap().to_string();
    let second_folder = second["folder"].as_str().unwrap().to_string();

    let out = support::command()
        .args(["report", "--run", "ABC-12"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("names more than one run"), "{stderr}");
    assert!(stderr.contains(&first_id), "{stderr}");
    assert!(stderr.contains(&second_id), "{stderr}");
    assert!(stderr.contains(&first_folder), "{stderr}");
    assert!(stderr.contains(&second_folder), "{stderr}");

    // Free-form start request text containing `--run ABC-12` is neither rewritten nor refused.
    let switched = adlc_conformance::test_env::git()
        .args(["checkout", "-qb", "third"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(switched.success());
    let (code, third) = run(&repo, &["start", "Explain", "--run", "ABC-12"]);
    assert_eq!(code, 0, "{third}");
    let third_id = third["run"].as_str().unwrap();
    let state: Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(".git/adlc-next/runs/{third_id}/state.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(state["request"], "Explain --run ABC-12");
}

#[cfg(unix)]
fn terminal_output(mut command: std::process::Command) -> std::process::Output {
    use adlc_conformance::terminal::{TERMINAL_DEADLINE, output_with_open_stdin};
    // Keep stdin open so script does not echo EOF into the terminal output.
    output_with_open_stdin(&mut command, b"", TERMINAL_DEADLINE)
}

#[cfg(unix)]
#[test]
fn explicit_json_is_json_on_a_terminal() {
    if adlc_conformance::test_env::skip_without_program(
        "terminal check",
        "script",
        &["--version"],
        "Install script (util-linux).",
    ) {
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
    if adlc_conformance::test_env::skip_without_program(
        "terminal check",
        "script",
        &["--version"],
        "Install script (util-linux).",
    ) {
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
    let dir = adlc_conformance::target_scratch!("version-flag");
    for flag in ["-V", "--version"] {
        let out = support::command()
            .arg(flag)
            .current_dir(&dir)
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
    let dir = adlc_conformance::target_scratch!("conformance");
    let mut child = support::command()
        .args(["conformance", area])
        .current_dir(&dir)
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

/// A switched one-off mutation reply from a working directory outside every clone refuses at
/// once, before any baseline, and names the next action (contract, "Mutation: switched build").
#[test]
fn conformance_mutate_switched_outside_a_clone_refuses_at_once() {
    use std::io::Write;
    use std::process::Stdio;
    let repo = scratch_repo("conformance-switched-repo");
    let outside = adlc_conformance::fixture::outside_git_scratch("conformance-switched-cwd");
    let input = json!({"id":"outside","pack":"rust","switched":true,"coverage":false,
        "reuseBaselines":false,"repo":repo.path,"testCommand":"cargo test",
        "changed":[{"file":"src/lib.rs","lines":null}]});
    let mut child = support::command()
        .args(["conformance", "mutate"])
        .current_dir(&outside)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{input}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["id"], "outside", "{reply}");
    assert!(reply["mutants"].is_null(), "{reply}");
    let error = reply["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("The switched build cannot copy the source")
            && error.contains("The working directory is not inside a git clone."),
        "{reply}"
    );
    assert_eq!(
        reply["next"], "Run from the clone, or from a directory inside it, then retry.",
        "{reply}"
    );
}

#[test]
fn conformance_usage_errors_exit_2() {
    let dir = adlc_conformance::target_scratch!("conformance-usage");
    for args in [&["conformance"][..], &["conformance", "x"]] {
        let out = support::command()
            .args(args)
            .current_dir(&dir)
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
    let text = include_str!("../../../../conformance/vectors/signing/identity.jsonl");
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
    let text = include_str!("../../../../conformance/vectors/signing/local-signature.jsonl");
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
    let text = include_str!("../../../../conformance/vectors/evidence/statements.jsonl");
    let replies = conformance("statements", text);
    let vectors: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), vectors.len());
    for (reply, vector) in replies.iter().zip(vectors) {
        assert_eq!(reply["id"], vector["id"]);
        assert_eq!(reply["outcome"], vector["expect"], "{}", vector["id"]);
        if let Some(tip) = vector.get("chainTip") {
            assert_eq!(reply["chainTip"], *tip, "{}", vector["id"]);
        }
    }
}

#[test]
fn scrub_conformance_vectors_run_through_binary() {
    let vectors: Vec<Value> = include_str!("../../../../conformance/vectors/evidence/scrub.jsonl")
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

/// `adlc-next update` against stub `gh` and `cargo` programs. The binary under test runs from a copy, so the
/// copy is what update replaces.
#[cfg(unix)]
mod update {
    use super::support::{BIN, write_executable, write_executable_in_checkout};
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Output, Stdio};

    const NEW_VERSION: &str = "9.9.9";
    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    const GH: &str = r#"#!/bin/sh
printf '%s\n' "gh $*" >> "$UPDATE_LOG"
F="$UPDATE_FIXTURES"
case "$1" in
api)
  case "$2" in
    *"/releases?per_page="*) cat "$F/releases.json" ;;
    */releases/tags/*)
      t="${2##*/}"
      if [ -f "$F/tag-$t.json" ]; then cat "$F/tag-$t.json"; else echo "gh: Not Found (HTTP 404)" >&2; exit 1; fi ;;
    */commits/*) cat "$F/commit.json" ;;
    *) echo "unexpected api $2" >&2; exit 1 ;;
  esac ;;
release)
  dir=""; prev=""
  for a in "$@"; do [ "$prev" = "--dir" ] && dir="$a"; prev="$a"; done
  prev=""
  for a in "$@"; do
    if [ "$prev" = "--pattern" ]; then cp "$F/assets/$a" "$dir/" || exit 1; fi
    prev="$a"
  done ;;
*) echo "unexpected gh $*" >&2; exit 1 ;;
esac
"#;

    const CARGO: &str = r#"#!/bin/sh
printf '%s\n' "cargo $*" >> "$UPDATE_LOG"
if [ "$1" = "--version" ]; then echo "cargo 1.0.0"; exit 0; fi
root=""; prev=""
for a in "$@"; do [ "$prev" = "--root" ] && root="$a"; prev="$a"; done
printf 'build env %s %s %s\n' "$ADLC_BUILD_BRANCH" "$ADLC_BUILD_COMMIT" "$ADLC_BUILD_COMMIT_TIME" >> "$UPDATE_LOG"
mkdir -p "$root/bin" && cp "$UPDATE_FIXTURES/new-adlc-next" "$root/bin/adlc-next"
"#;

    const NEW_BINARY: &str = r#"#!/bin/sh
case "$1" in
  --version) echo "adlc-next 9.9.9" ;;
  doctor) echo "new doctor ran" >> "$UPDATE_LOG"; echo OK ;;
esac
"#;

    fn platform() -> &'static str {
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            "aarch64-apple-darwin"
        } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
            "x86_64-apple-darwin"
        } else if cfg!(target_arch = "aarch64") {
            "aarch64-unknown-linux-musl"
        } else {
            "x86_64-unknown-linux-musl"
        }
    }

    fn sha256(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    struct Bed {
        root: PathBuf,
        installed: PathBuf,
        fixtures: PathBuf,
        log: PathBuf,
        original: Vec<u8>,
        _scratch: adlc_conformance::fixture::Scratch,
    }

    impl Bed {
        fn new(name: &str) -> Self {
            Self::at(name, "install")
        }

        fn at(name: &str, install: &str) -> Self {
            let scratch = adlc_conformance::target_scratch!(&format!("update-{name}"));
            let root = scratch.path.clone();
            let fixtures = root.join("fixtures");
            for folder in [
                root.join(install),
                root.join("stubs"),
                root.join("tmp"),
                fixtures.join("assets"),
            ] {
                fs::create_dir_all(folder).unwrap();
            }
            let installed = root.join(install).join("adlc-next");
            let original = fs::read(BIN).unwrap();
            // Update renames a new file over the installed one and never writes it in place.
            adlc_conformance::fixture::link_or_copy(std::path::Path::new(BIN), &installed).unwrap();
            // Update runs gh from plain PATH, so a gh inside the checkout still runs.
            write_executable_in_checkout(&root.join("stubs/gh"), GH, 0o755);
            write_executable(&root.join("stubs/cargo"), CARGO, 0o755);
            write_executable(&fixtures.join("new-adlc-next"), NEW_BINARY, 0o755);
            fs::write(
                fixtures.join("commit.json"),
                format!(r#"{{"sha":"{COMMIT}","commit":{{"committer":{{"date":"2026-11-22T19:33:02Z"}}}}}}"#),
            )
            .unwrap();
            let bed = Self {
                log: root.join("log"),
                root,
                installed,
                fixtures,
                original,
                _scratch: scratch,
            };
            fs::write(&bed.log, "").unwrap();
            bed
        }

        /// Publish `version` with the given assets, newest first in the release list.
        fn releases(&self, releases: &[(&str, &[String])]) {
            let json: Vec<String> = releases
                .iter()
                .map(|(version, assets)| {
                    let assets: Vec<String> =
                        assets.iter().map(|name| format!(r#"{{"name":"{name}"}}"#)).collect();
                    let release = format!(
                        r#"{{"tag_name":"v{version}","draft":false,"prerelease":true,"published_at":"2026-11-22T04:07:50Z","assets":[{}]}}"#,
                        assets.join(",")
                    );
                    fs::write(self.fixtures.join(format!("tag-v{version}.json")), &release).unwrap();
                    release
                })
                .collect();
            fs::write(
                self.fixtures.join("releases.json"),
                format!("[{}]", json.join(",")),
            )
            .unwrap();
        }

        /// The archive layout: one `.tar.gz` holding `adlc-next`, listed in `SHA256SUMS`.
        fn archive_release(&self, version: &str) -> Vec<String> {
            let pack = self.root.join(format!("pack-{version}"));
            fs::create_dir_all(&pack).unwrap();
            write_executable(
                &pack.join("adlc-next"),
                &NEW_BINARY.replace(NEW_VERSION, version),
                0o755,
            );
            let name = format!("adlc-next-{version}-{}.tar.gz", platform());
            let archive = self.fixtures.join("assets").join(&name);
            let status = Command::new("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(&pack)
                .arg("adlc-next")
                .status()
                .unwrap();
            assert!(status.success());
            let sum = sha256(&fs::read(&archive).unwrap());
            // Each release's archive adds its line to the checksum file.
            let sums = self.fixtures.join("assets/SHA256SUMS");
            let before = fs::read_to_string(&sums).unwrap_or_default();
            fs::write(&sums, format!("{before}{sum}  {name}\n")).unwrap();
            vec![name, "SHA256SUMS".into()]
        }

        /// The older layout: a raw executable listed in `SHA256SUMS`.
        fn raw_release(&self, version: &str) -> Vec<String> {
            let name = format!("adlc-next-{version}-{}", platform());
            fs::write(self.fixtures.join("assets").join(&name), NEW_BINARY).unwrap();
            let sum = sha256(NEW_BINARY.as_bytes());
            fs::write(
                self.fixtures.join("assets/SHA256SUMS"),
                format!("{sum}  {name}\n"),
            )
            .unwrap();
            vec![name, "SHA256SUMS".into()]
        }

        fn command(&self, args: &[&str]) -> Command {
            let mut command = Command::new(&self.installed);
            command
                .args(args)
                .env_clear()
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", self.root.join("stubs").display()),
                )
                .env("HOME", &self.root)
                .env("USERPROFILE", &self.root)
                .env("TMPDIR", self.root.join("tmp"))
                .env("TZ", "UTC")
                .env("LC_ALL", "C")
                .env("UPDATE_LOG", &self.log)
                .env("UPDATE_FIXTURES", &self.fixtures)
                .current_dir(&self.root);
            command
        }

        fn run(&self, args: &[&str]) -> Output {
            self.command(args).stdin(Stdio::null()).output().unwrap()
        }

        /// Run on a terminal through `script`, typing `input`. `None` when `script` is missing.
        fn run_on_terminal(&self, args: &[&str], input: &str) -> Option<Output> {
            self.run_on_terminal_as(&self.installed, args, input)
        }

        /// [`Self::run_on_terminal`], starting the core by `program`.
        fn run_on_terminal_as(
            &self,
            program: &std::path::Path,
            args: &[&str],
            input: &str,
        ) -> Option<Output> {
            if adlc_conformance::test_env::skip_without_program(
                "terminal check",
                "script",
                &["--version"],
                "Install script (util-linux).",
            ) {
                return None;
            }
            let mut command = Command::new("script");
            if cfg!(target_os = "macos") {
                command.args(["-q", "/dev/null"]).arg(program).args(args);
            } else {
                let quoted = format!("'{}' {}", program.display(), args.join(" "));
                command.args(["-q", "-e", "-c", &quoted, "/dev/null"]);
            }
            let template = self.command(&[]);
            command.env_clear().current_dir(&self.root);
            for (key, value) in template.get_envs() {
                if let Some(value) = value {
                    command.env(key, value);
                }
            }
            command.env("TERM", "dumb");
            Some(adlc_conformance::terminal::output_with_open_stdin(
                &mut command,
                input.as_bytes(),
                adlc_conformance::terminal::TERMINAL_DEADLINE,
            ))
        }

        fn log(&self) -> String {
            fs::read_to_string(&self.log).unwrap()
        }

        fn replaced(&self) -> bool {
            String::from_utf8_lossy(&fs::read(&self.installed).unwrap()).contains("new doctor ran")
        }

        fn unchanged(&self) -> bool {
            fs::read(&self.installed).unwrap() == self.original
        }

        fn temp_left(&self) -> Vec<String> {
            fs::read_dir(self.root.join("tmp"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        }
    }

    fn stderr(output: &Output) -> String {
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    /// Everything a terminal run printed: `script` puts the program's stdout and stderr on its own stdout.
    fn shown(output: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    #[test]
    fn without_a_terminal_an_update_installs_its_target_without_a_question() {
        // (bed, arguments, the version that a branch build reports, what the log shows, the
        // refusal). A newer release and a branch build install: the named target is the decision.
        // A core older than the running one refuses `update-older`, because nobody confirms the
        // step back, and names the owner's routes.
        for (name, args, built, logged, refusal) in [
            (
                "agent-newest",
                vec!["update"],
                NEW_VERSION,
                format!("gh release download v{NEW_VERSION}"),
                None,
            ),
            (
                "agent-named",
                vec!["update", "v9.9.9"],
                NEW_VERSION,
                format!("gh release download v{NEW_VERSION}"),
                None,
            ),
            (
                "agent-older",
                vec!["update", "v0.0.1"],
                NEW_VERSION,
                "releases/tags/v0.0.1".to_string(),
                Some(
                    "`/adlc-next-update release v0.0.1`, or to run `adlc-next update v0.0.1` in a terminal",
                ),
            ),
            (
                "agent-branch",
                vec!["update", "main"],
                NEW_VERSION,
                format!("--rev {COMMIT}"),
                None,
            ),
            (
                "agent-older-branch",
                vec!["update", "main"],
                "0.0.1",
                format!("--rev {COMMIT}"),
                Some("`/adlc-next-update main`, or to run `adlc-next update main` in a terminal"),
            ),
        ] {
            let bed = Bed::new(name);
            let assets = bed.archive_release(NEW_VERSION);
            let older = bed.archive_release("0.0.1");
            bed.releases(&[(NEW_VERSION, &assets), ("0.0.1", &older)]);
            write_executable(
                &bed.fixtures.join("new-adlc-next"),
                &NEW_BINARY.replace(NEW_VERSION, built),
                0o755,
            );
            let output = bed.run(&args);
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                stderr(&output)
            );
            assert!(!text.contains("[Y/n]"), "{args:?}: {text}");
            let log = bed.log();
            assert!(log.contains(&logged), "{args:?}: {log}");
            match refusal {
                None => {
                    assert_eq!(output.status.code(), Some(0), "{args:?}: {text}");
                    assert!(bed.replaced(), "{args:?}: {text}");
                    assert!(log.contains("new doctor ran"), "{args:?}: {log}");
                }
                Some(routes) => {
                    assert_eq!(output.status.code(), Some(1), "{name}: {text}");
                    assert!(
                        stderr(&output).starts_with("adlc-next: update-older: "),
                        "{name}: {text}"
                    );
                    assert!(stderr(&output).contains(routes), "{name}: {text}");
                    assert!(bed.unchanged(), "{name}: {text}");
                    assert!(!log.contains("release download"), "{name}: {log}");
                    assert!(!log.contains("doctor ran"), "{name}: {log}");
                    assert!(bed.temp_left().is_empty(), "{name}: {:?}", bed.temp_left());
                }
            }
        }
        // An eval process never replaces the core that it measures.
        let bed = Bed::new("agent-eval");
        let assets = bed.archive_release(NEW_VERSION);
        bed.releases(&[(NEW_VERSION, &assets)]);
        let eval = ["ADLC", "NEXT", "EVAL"].join("_");
        let output = bed
            .command(&["update", "v9.9.9"])
            .env(eval, bed.root.join("eval.json"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("An eval process cannot update"),
            "{}",
            stderr(&output)
        );
        assert!(bed.unchanged());
        assert!(bed.log().is_empty(), "{}", bed.log());
    }

    #[test]
    fn on_a_terminal_the_newest_release_installs_after_yes_and_runs_its_doctor() {
        let bed = Bed::new("newest");
        let assets = bed.archive_release(NEW_VERSION);
        bed.releases(&[(NEW_VERSION, &assets), ("0.0.1", &[])]);
        let Some(output) = bed.run_on_terminal(&["update"], "y\n") else {
            return;
        };
        let text = shown(&output);
        assert!(
            text.contains(&format!(
                "Install adlc-next v{NEW_VERSION} into {}? [Y/n]",
                bed.installed.canonicalize().unwrap().display()
            )),
            "{text}"
        );
        assert!(bed.replaced(), "{text}");
        let log = bed.log();
        assert!(
            log.contains(&format!("gh release download v{NEW_VERSION}")),
            "{log}"
        );
        assert!(log.contains("new doctor ran"), "{log}");
        assert!(text.contains("Installed adlc-next 9.9.9"), "{text}");
        assert!(text.contains("switch to the new core"), "{text}");
        assert!(bed.temp_left().is_empty(), "{:?}", bed.temp_left());
    }

    #[test]
    fn a_named_release_installs_and_an_unknown_one_refuses() {
        let bed = Bed::new("named");
        let assets = bed.archive_release(NEW_VERSION);
        bed.releases(&[(NEW_VERSION, &assets)]);
        let Some(unknown) = bed.run_on_terminal(&["update", "v8.0.0"], "y\n") else {
            return;
        };
        assert_eq!(unknown.status.code(), Some(1));
        assert!(
            shown(&unknown).contains("No release v8.0.0"),
            "{}",
            shown(&unknown)
        );
        assert!(bed.unchanged());
        let named = bed.run_on_terminal(&["update", "v9.9.9"], "y\n").unwrap();
        assert_eq!(named.status.code(), Some(0), "{}", shown(&named));
        assert!(bed.replaced());
        // On a terminal, the person's yes confirms a release older than the running core.
        let bed = Bed::new("named-older");
        let older = bed.archive_release("0.0.1");
        bed.releases(&[("0.0.1", &older)]);
        let output = bed.run_on_terminal(&["update", "v0.0.1"], "y\n").unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", shown(&output));
        assert!(
            shown(&output).contains("Install adlc-next v0.0.1 into"),
            "{}",
            shown(&output)
        );
        assert!(bed.replaced(), "{}", shown(&output));
    }

    #[test]
    fn the_older_raw_binary_layout_still_installs() {
        let bed = Bed::new("raw");
        let assets = bed.raw_release(NEW_VERSION);
        bed.releases(&[(NEW_VERSION, &assets)]);
        let Some(output) = bed.run_on_terminal(&["update", "v9.9.9"], "y\n") else {
            return;
        };
        assert_eq!(output.status.code(), Some(0), "{}", shown(&output));
        assert!(bed.replaced());
    }

    #[test]
    fn update_refuses_under_another_program_name() {
        let bed = Bed::new("renamed");
        let assets = bed.archive_release(NEW_VERSION);
        bed.releases(&[(NEW_VERSION, &assets)]);
        let link = bed.root.join("other-name");
        std::os::unix::fs::symlink(&bed.installed, &link).unwrap();
        let Some(output) = bed.run_on_terminal_as(&link, &["update", "v9.9.9"], "y\n") else {
            return;
        };
        assert_eq!(output.status.code(), Some(1), "{}", shown(&output));
        assert!(
            shown(&output).contains("runs only under the name adlc-next"),
            "{}",
            shown(&output)
        );
        assert!(bed.unchanged());
        assert!(!bed.log().contains("release download"), "{}", bed.log());
    }

    #[test]
    fn a_checksum_mismatch_refuses_and_keeps_the_current_binary() {
        let bed = Bed::new("checksum");
        let assets = bed.archive_release(NEW_VERSION);
        bed.releases(&[(NEW_VERSION, &assets)]);
        let name = &assets[0];
        fs::write(
            bed.fixtures.join("assets/SHA256SUMS"),
            format!("{}  {name}\n", "0".repeat(64)),
        )
        .unwrap();
        let Some(output) = bed.run_on_terminal(&["update", "v9.9.9"], "y\n") else {
            return;
        };
        assert_eq!(output.status.code(), Some(1));
        assert!(
            shown(&output).contains("does not match its checksum"),
            "{}",
            shown(&output)
        );
        assert!(bed.unchanged());
        assert!(!bed.log().contains("new doctor ran"));
        assert!(bed.temp_left().is_empty());
    }

    #[test]
    fn a_release_without_a_download_for_this_computer_refuses() {
        let bed = Bed::new("platform");
        bed.releases(&[(
            NEW_VERSION,
            &[
                "adlc-next-9.9.9-sparc-unknown-netbsd.tar.gz".into(),
                "SHA256SUMS".into(),
            ],
        )]);
        let Some(output) = bed.run_on_terminal(&["update", "v9.9.9"], "y\n") else {
            return;
        };
        assert_eq!(output.status.code(), Some(1));
        assert!(
            shown(&output).contains("has no download for this computer"),
            "{}",
            shown(&output)
        );
        assert!(bed.unchanged());
    }

    #[test]
    fn on_a_terminal_the_installed_release_installs_again_on_yes_or_enter_but_not_on_no() {
        let version = env!("CARGO_PKG_VERSION");
        let tag = format!("v{version}");
        for (name, input, again) in [
            ("same-yes", "Y\n", true),
            ("same-enter", "\n", true),
            ("same-no", "n\n", false),
        ] {
            let bed = Bed::new(name);
            let assets = bed.archive_release(version);
            bed.releases(&[(version, &assets)]);
            let Some(output) = bed.run_on_terminal(&["update", &tag], input) else {
                return;
            };
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(
                text.contains(&format!(
                    "adlc-next {version} is already installed. Install it again? [Y/n]"
                )),
                "{text}"
            );
            assert_eq!(bed.replaced(), again, "{input:?}: {text}");
            assert_eq!(
                text.contains("Nothing changed."),
                !again,
                "{input:?}: {text}"
            );
        }
    }

    #[test]
    fn an_npm_install_refuses_and_names_the_npm_command() {
        let bed = Bed::at("npm", "node_modules/@mentimeter/adlc-next-darwin-arm64/bin");
        let output = bed.run(&["update", "v9.9.9"]);
        assert_eq!(output.status.code(), Some(1));
        assert!(
            stderr(&output).contains("came from npm"),
            "{}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains("npm install -g @mentimeter/adlc-next@9.9.9"),
            "{}",
            stderr(&output)
        );
        assert!(bed.unchanged());
        assert!(bed.log().is_empty(), "{}", bed.log());
    }

    #[test]
    fn update_usage_errors_exit_two() {
        let bed = Bed::new("usage");
        for args in [
            vec!["update", "a", "b"],
            vec!["update", ""],
            vec!["--session", "s", "update"],
            vec!["--run", "T", "update", "main"],
            vec!["update", "--yes", "--yes"],
            vec!["update", "main", "--yes", "--yes"],
            vec!["update", "--yes", "a", "b"],
            vec!["update", "a", "--yes", "b"],
            vec!["update", "--yes", ""],
        ] {
            assert_eq!(bed.run(&args).status.code(), Some(2), "{args:?}");
        }
        let help = bed.run(&["update", "--help"]);
        assert!(help.status.success(), "{help:?}");
        assert!(String::from_utf8_lossy(&help.stdout).contains("Usage: adlc-next"));
        assert!(bed.log().is_empty());
        assert!(bed.unchanged());
    }

    #[test]
    fn on_a_terminal_yes_installs_without_a_question() {
        for (name, args) in [
            ("yes-newest", vec!["update", "--yes"]),
            ("yes-named", vec!["update", "v9.9.9", "--yes"]),
            ("yes-branch", vec!["update", "--yes", "main"]),
        ] {
            let bed = Bed::new(name);
            let assets = bed.archive_release(NEW_VERSION);
            bed.releases(&[(NEW_VERSION, &assets), ("0.0.1", &[])]);
            let Some(output) = bed.run_on_terminal(&args, "") else {
                return;
            };
            let text = shown(&output);
            assert_eq!(output.status.code(), Some(0), "{args:?}: {text}");
            assert!(!text.contains("[Y/n]"), "{args:?}: {text}");
            assert!(!text.contains("Nothing changed"), "{args:?}: {text}");
            assert!(bed.replaced(), "{args:?}: {text}");
            let log = bed.log();
            assert!(log.contains("new doctor ran"), "{args:?}: {log}");
            assert!(bed.temp_left().is_empty(), "{:?}", bed.temp_left());
        }
    }

    #[test]
    fn yes_installs_an_older_main_build() {
        for (name, args, on_terminal) in [
            ("main-yes-a", vec!["update", "main", "--yes"], true),
            ("main-yes-b", vec!["update", "--yes", "main"], true),
            ("main-yes-c", vec!["update", "main", "--yes"], false),
            ("main-yes-d", vec!["update", "--yes", "main"], false),
        ] {
            let bed = Bed::new(name);
            write_executable(
                &bed.fixtures.join("new-adlc-next"),
                &NEW_BINARY.replace(NEW_VERSION, "0.0.1"),
                0o755,
            );
            let output = if on_terminal {
                let Some(output) = bed.run_on_terminal(&args, "") else {
                    return;
                };
                output
            } else {
                bed.run(&args)
            };
            let text = shown(&output);
            assert_eq!(output.status.code(), Some(0), "{args:?}: {text}");
            assert!(!text.contains("update-older"), "{args:?}: {text}");
            assert!(!text.contains("[Y/n]"), "{args:?}: {text}");
            assert!(bed.replaced(), "{args:?}: {text}");
            let log = bed.log();
            assert!(log.contains(&format!("--rev {COMMIT}")), "{args:?}: {log}");
            assert!(log.contains("new doctor ran"), "{args:?}: {log}");
        }
    }

    #[test]
    fn on_a_terminal_yes_refuses_an_older_release_or_branch() {
        for (name, args, logged) in [
            (
                "yes-older-release",
                vec!["update", "v0.0.1", "--yes"],
                "releases/tags/v0.0.1",
            ),
            (
                "yes-older-branch",
                vec!["update", "--yes", "some-branch"],
                "--rev",
            ),
        ] {
            let bed = Bed::new(name);
            let assets = bed.archive_release(NEW_VERSION);
            let older = bed.archive_release("0.0.1");
            bed.releases(&[(NEW_VERSION, &assets), ("0.0.1", &older)]);
            write_executable(
                &bed.fixtures.join("new-adlc-next"),
                &NEW_BINARY.replace(NEW_VERSION, "0.0.1"),
                0o755,
            );
            let Some(output) = bed.run_on_terminal(&args, "") else {
                return;
            };
            let text = shown(&output);
            assert_eq!(output.status.code(), Some(1), "{args:?}: {text}");
            assert!(text.contains("update-older"), "{args:?}: {text}");
            assert!(!text.contains("[Y/n]"), "{args:?}: {text}");
            assert!(bed.unchanged(), "{args:?}: {text}");
            let log = bed.log();
            assert!(log.contains(logged), "{args:?}: {log}");
            assert!(!log.contains("release download"), "{args:?}: {log}");
            assert!(!log.contains("doctor ran"), "{args:?}: {log}");
            assert!(bed.temp_left().is_empty(), "{:?}", bed.temp_left());
        }
    }

    #[test]
    fn on_a_terminal_a_branch_build_asks_then_builds_the_commit_it_showed() {
        let bed = Bed::new("branch-yes");
        let Some(output) = bed.run_on_terminal(&["update", "main"], "maybe\nYES\n") else {
            return;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.contains("Install adlc-next from branch main at 01234567 (2026-11-22 19:33 UTC)?\r\nThis builds code that may not be reviewed. [Y/n]"),
            "{text}"
        );
        assert!(text.contains("Answer y or n."), "{text}");
        let log = bed.log();
        assert!(log.contains(&format!("--rev {COMMIT}")), "{log}");
        assert!(
            log.contains("--locked --git https://github.com/mentimeter/adlc-next"),
            "{log}"
        );
        assert!(
            log.contains(&format!("build env main {COMMIT} 1795375982")),
            "{log}"
        );
        assert!(log.contains("new doctor ran"), "{log}");
        assert!(bed.replaced(), "{text}");
    }

    #[test]
    fn on_a_terminal_no_builds_nothing() {
        let bed = Bed::new("branch-no");
        let Some(output) = bed.run_on_terminal(&["update", "main"], "No\n") else {
            return;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("Nothing changed."), "{text}");
        assert!(!bed.log().contains("cargo install"), "{}", bed.log());
        assert!(bed.unchanged());
    }

    #[test]
    fn on_a_terminal_enter_builds_the_branch() {
        let bed = Bed::new("branch-enter");
        let Some(output) = bed.run_on_terminal(&["update", "main"], "\n") else {
            return;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(!text.contains("Nothing changed."), "{text}");
        assert!(bed.log().contains("cargo install"), "{}", bed.log());
        assert!(bed.replaced(), "{text}");
    }
}

#[test]
fn hook_denies_input_over_the_cap_without_judging_it() {
    use std::io::Write;
    use std::process::Stdio;
    let repo = scratch_repo("cli-hook-cap");
    let big = format!(
        r#"{{"session_id":"s","tool_name":"Bash","tool_input":{{"command":"{}"}}}}"#,
        "a".repeat(4 * 1024 * 1024)
    );
    let mut child = support::command()
        .args(["hook", "pre-tool-use"])
        .current_dir(&repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // The core drains the input, so the whole write succeeds.
    stdin.write_all(big.as_bytes()).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(
        reply["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .contains("1 MiB cap")
    );
}

#[cfg(unix)]
#[test]
fn hook_stops_when_its_parent_dies() {
    let repo = scratch_repo("cli-hook-orphan");
    let fifo = repo.join("hook-in");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    if !made.is_ok_and(|status| status.success()) {
        return;
    }
    // The shell starts the core with a stdin that never ends, prints its pid and exits.
    let script = r#"sleep 20 > "$1" 2>/dev/null & "$2" hook stop < "$1" > /dev/null 2>&1 & echo $!; sleep 1"#;
    // The shell gives the core its whole environment, so it starts with an empty one.
    let out = adlc_conformance::core::clean_command("sh")
        .args(["-c", script, "sh"])
        .arg(&fifo)
        .arg(BIN)
        .current_dir(&repo)
        .output()
        .unwrap();
    let pid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(!pid.is_empty(), "no pid from the shell");
    let alive = || {
        std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    let mut gone = false;
    for _ in 0..50 {
        if !alive() {
            gone = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(gone, "the core kept running after its parent died");
}

#[cfg(unix)]
#[test]
fn hook_stops_when_its_parent_is_gone_before_it_starts() {
    let in_ci = std::env::var_os("CI").is_some();
    let repo = scratch_repo("cli-hook-born-orphan");
    let fifo = repo.join("hook-in");
    match std::process::Command::new("mkfifo").arg(&fifo).status() {
        Ok(status) => assert!(status.success(), "mkfifo failed: {status}"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !in_ci => return,
        Err(error) => panic!("mkfifo is needed for this test: {error}"),
    }
    let stderr = repo.join("core-stderr");
    // The shell prints the pid of a subshell and exits. The subshell waits until the shell is gone,
    // so the core that it becomes starts with a parent that is already gone. It keeps its pid.
    let script = r#"
sleep 20 2>/dev/null 1<> "$1" &
outer=$$
(
  n=0
  while kill -0 "$outer" 2>/dev/null && [ "$n" -lt 100 ]; do sleep 0.1; n=$((n+1)); done
  exec "$2" hook stop < "$1" > /dev/null
) > /dev/null 2> "$3" &
echo $!
"#;
    let out = adlc_conformance::core::clean_command("sh")
        .args(["-c", script, "sh"])
        .arg(&fifo)
        .arg(BIN)
        .arg(&stderr)
        .current_dir(&repo)
        .output()
        .unwrap();
    let pid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(!pid.is_empty(), "no pid from the shell");
    let parent_of = || {
        let out = std::process::Command::new("ps")
            .args(["-o", "ppid=", "-p", &pid])
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!text.is_empty()).then_some(text)
    };
    let stopped = || {
        std::fs::read_to_string(&stderr)
            .unwrap_or_default()
            .contains("the hook process ended")
    };
    let mut seen = false;
    for _ in 0..150 {
        if stopped() {
            seen = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let parent = parent_of();
    let _ = std::process::Command::new("kill").arg(&pid).status();
    if seen {
        return;
    }
    let text = std::fs::read_to_string(&stderr).unwrap_or_default();
    match parent {
        None => panic!("the core did not start or ended without its stop message: {text:?}"),
        Some(parent) if parent == "1" => {
            panic!("the core kept running although its parent was gone when it started")
        }
        // Another reaper keeps the core's parent alive, so the core has nothing to stop for.
        Some(_) if !in_ci => {}
        Some(parent) => panic!("the core was adopted by process {parent}, not by process 1"),
    }
}

/// Runs `adlc-next start` as a Claude Code shell does, in a cloud session or not.
fn start_in_claude_code(repo: &Path, cloud: bool) -> Value {
    let mut command = support::command();
    command
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env("CLAUDECODE", "1")
        .args(["start", "Export rows"])
        .current_dir(repo);
    if cloud {
        command.env("CLAUDE_CODE_REMOTE", "true");
    }
    let out = command.output().expect("cannot run adlc-next");
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn commit_config(repo: &Path, config: &Value) {
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(repo.join(".adlc/config.json"), config.to_string()).unwrap();
    for args in [
        &["add", "--", ".adlc/config.json"][..],
        &["commit", "-q", "--no-gpg-sign", "-m", "Config"][..],
    ] {
        let status = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(repo)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

const NO_ROUTE: &str = "The run base lists no key in humanGates.grantKeys";

#[test]
fn start_says_when_the_base_requires_remote_approvals_but_lists_no_key() {
    let repo = scratch_repo("cli-required-no-grant-key");
    commit_config(
        &repo,
        &json!({"signing":{"mode":"unsigned"},"humanGates":{"remoteApproval":"required"}}),
    );
    // Not a cloud session: the base alone closes the terminal and chat routes.
    let reply = start_in_claude_code(&repo, false);
    assert_eq!(reply["ok"], true, "{reply}");
    let notice = reply["notice"].as_str().unwrap_or_default();
    assert!(
        notice.contains("The run base sets humanGates.remoteApproval to required"),
        "{reply}"
    );
    assert!(notice.contains(NO_ROUTE), "{reply}");
}

#[test]
fn start_in_a_cloud_session_says_when_the_base_lists_no_grant_key() {
    let repo = scratch_repo("cli-cloud-no-grant-key");
    commit_config(&repo, &json!({"signing":{"mode":"unsigned"}}));
    let reply = start_in_claude_code(&repo, true);
    assert_eq!(reply["ok"], true, "{reply}");
    let notice = reply["notice"].as_str().unwrap_or_default();
    assert!(
        notice.contains("This is a cloud session: the owner has no terminal here"),
        "{reply}"
    );
    assert!(notice.contains(NO_ROUTE), "{reply}");
    assert!(
        notice.contains("Add the owner's SSH public key to humanGates.grantKeys in .adlc/config.json on the default branch"),
        "{reply}"
    );
    assert!(
        notice.contains("stop this run and start a new one"),
        "{reply}"
    );
}

#[test]
fn start_gives_no_route_notice_outside_a_cloud_session_or_with_a_grant_key() {
    let local = scratch_repo("cli-local-no-grant-key");
    commit_config(&local, &json!({"signing":{"mode":"unsigned"}}));
    let reply = start_in_claude_code(&local, false);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        !reply["notice"]
            .as_str()
            .unwrap_or_default()
            .contains(NO_ROUTE),
        "{reply}"
    );

    let keyed = scratch_repo("cli-cloud-grant-key");
    // A key line of the shape that grantKeys holds, made at run time.
    let key = format!("ssh-ed25519 {} synthetic", "A".repeat(68));
    commit_config(
        &keyed,
        &json!({"signing":{"mode":"unsigned"},"humanGates":{"grantKeys":[key]}}),
    );
    let reply = start_in_claude_code(&keyed, true);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        !reply["notice"]
            .as_str()
            .unwrap_or_default()
            .contains(NO_ROUTE),
        "{reply}"
    );
}
