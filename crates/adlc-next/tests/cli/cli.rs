//! The command line, one process per call.

use crate::support;

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use support::{BIN, scratch_repo};

/// Runs `adlc-next args` in `repo`; returns the exit code and the parsed reply.
fn run(repo: &Path, args: &[&str]) -> (i32, Value) {
    run_env(repo, &[], args)
}

/// A command for the binary under test in `repo` with extra environment values.
fn cli_command(repo: &Path, envs: &[(&str, &str)], args: &[&str]) -> std::process::Command {
    let mut command = support::command();
    command
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .args(args)
        .current_dir(repo);
    for (key, value) in envs {
        command.env(key, value);
    }
    command
}

/// Runs `adlc-next args` in `repo` with extra environment values.
fn run_env(repo: &Path, envs: &[(&str, &str)], args: &[&str]) -> (i32, Value) {
    let out = cli_command(repo, envs, args)
        .output()
        .expect("cannot run adlc-next");
    let code = out.status.code().expect("exit code");
    let text = String::from_utf8_lossy(&out.stdout);
    let reply = serde_json::from_str(text.trim()).unwrap_or(Value::Null);
    (code, reply)
}

/// A repository list named by `ADLC_NEXT_REPOS`, in its own scratch folder.
fn repo_list(label: &str) -> (adlc_conformance::fixture::Scratch, PathBuf, String) {
    let dir = adlc_conformance::target_scratch!(&format!("{label}-list"));
    let path = dir.join("repos.json");
    std::fs::write(&path, "{\"repos\":[]}\n").unwrap();
    let text = path.to_str().unwrap().to_owned();
    (dir, path, text)
}

pub(crate) struct ListedRun {
    pub(crate) repo: adlc_conformance::fixture::Scratch,
    _list_dir: adlc_conformance::fixture::Scratch,
    pub(crate) common_dir: PathBuf,
    list_text: String,
    pub(crate) run: String,
    folder: String,
}

/// Starts a run in a repository that `ADLC_NEXT_REPOS` lists.
fn listed_run(label: &str, request: &str, commit: bool) -> ListedRun {
    let repo = scratch_repo(label);
    if commit {
        support::git(&repo, &["commit", "--allow-empty", "-qm", "Synthetic base"]);
    }
    let (_list_dir, path, list_text) = repo_list(label);
    let (code, started) = run_env(
        &repo,
        &[("ADLC_NEXT_REPOS", &list_text)],
        &["start", request],
    );
    assert_eq!(code, 0, "{started}");
    let common_dir = adlc::git::discover(&repo).unwrap().common_dir;
    assert_eq!(
        adlc::dashboard::repos::read(&path).unwrap(),
        vec![common_dir.clone()]
    );
    ListedRun {
        repo,
        _list_dir,
        common_dir,
        list_text,
        run: started["run"].as_str().unwrap().to_owned(),
        folder: started["folder"].as_str().unwrap().to_owned(),
    }
}

fn snapshot_tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, files);
            } else {
                files.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(dir, dir, &mut files);
    files
}

#[cfg(unix)]
fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._/:=".contains(&b))
    {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// Runs the binary in `dir` on a terminal through `script`, typing `input`.
#[cfg(unix)]
fn terminal_run(
    dir: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
    input: &str,
) -> Option<std::process::Output> {
    if adlc_conformance::test_env::skip_without_program(
        "terminal check",
        "script",
        &["--version"],
        "Install script (util-linux).",
    ) {
        return None;
    }
    let mut command = adlc_conformance::core::isolated_command("script");
    command
        .env("ADLC_NEXT_SETTINGS", support::held_settings())
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .current_dir(dir)
        .env("TERM", "dumb")
        .env("LC_ALL", "C.UTF-8");
    for (key, value) in envs {
        command.env(key, value);
    }
    if cfg!(target_os = "macos") {
        command.args(["-q", "/dev/null"]).arg(BIN).args(args);
    } else {
        let line = std::iter::once(BIN.to_string())
            .chain(args.iter().map(|arg| arg.to_string()))
            .map(|word| shell_quote(&word))
            .collect::<Vec<_>>()
            .join(" ");
        command.args(["-q", "-e", "-c", &line, "/dev/null"]);
    }
    Some(adlc_conformance::terminal::output_with_open_stdin(
        &mut command,
        input.as_bytes(),
        adlc_conformance::terminal::TERMINAL_DEADLINE,
    ))
}

#[cfg(unix)]
fn terminal_text(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout).replace('\r', ""),
        String::from_utf8_lossy(&output.stderr).replace('\r', "")
    )
}

#[cfg(unix)]
fn terminal_json(output: &std::process::Output) -> Value {
    let text = terminal_text(output);
    let line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with('{'))
        .unwrap_or_else(|| panic!("no JSON reply in terminal output:\n{text}"));
    serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}\n{text}"))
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
/// the old one. The answer changes no run (contract §7.1, "Update ADLC: `adlc-next update`").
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
    let recorded = adlc::kept_build::sha256_reader(std::fs::File::open(BIN).unwrap()).unwrap();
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
    let none = adlc::update_preview::OldBuilds {
        running: &|| None,
        kept: &|_| false,
    };
    let lines = adlc::update_preview::warning_lines(&answer, &none);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains(id) && lines[0].contains("`stub-one`"),
        "{lines:?}"
    );
}

/// An update during a run (contract §13, "The kept build"). The old build starts a run. Update
/// keeps the old build, warns about the run, and puts a new build on the installed path. The new
/// build cannot read the run, so a request of it goes to the kept copy through the command line.
/// A copy that does not have the run's recorded hash runs nothing.
#[cfg(unix)]
#[test]
fn a_run_goes_on_with_the_kept_build_after_an_update() {
    use adlc::kept_build;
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
    let lines = adlc::update_preview::warning_for(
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
    let lines = adlc::update_preview::warning_for(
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
    let notes = kept_build::keep_replaced(&installed, Some(&repo), adlc::worktree::now_secs());
    assert!(notes.is_empty(), "{notes:?}");
    std::fs::rename(&new_build, &installed).unwrap();
    assert!(
        copy.is_file(),
        "the old build is kept at {}",
        copy.display()
    );
    // With the run's own hash, the copy is usable; the run's record is unchanged.
    assert!(kept_build::usable(&kept_folder, &dir).is_ok());

    // A request through the command line: the new build sends it to the kept copy.
    let note = repo.join(format!(".adlc/changes/{folder_name}/stub-one.md"));
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    std::fs::write(&note, "Synthetic note\n").unwrap();
    let out = command(&installed).arg("next").output().unwrap();
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{reply}");
    assert_eq!(reply["run"], id.as_str(), "{reply}");
    assert_eq!(reply["step"], "stub-one", "{reply}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains(&copy.display().to_string()), "{stderr}");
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
fn opencode_session_resolution_stays_cli_unless_recorded_in_the_repository() {
    let long = "x".repeat(513);
    // (case, created session id, arguments, expected session)
    let cases: [(&str, Option<&str>, &[&str], &str); 14] = [
        ("no-env", None, &["next"], "cli"),
        ("empty", Some(""), &["next"], "cli"),
        ("space", Some("  "), &["next"], "cli"),
        ("slash", Some("a/b"), &["next"], "cli"),
        ("backslash", Some("a\\b"), &["next"], "cli"),
        ("parent-dir", Some("../child"), &["next"], "cli"),
        ("control", Some("bad\nid"), &["next"], "cli"),
        ("too-long", Some(long.as_str()), &["next"], "cli"),
        ("no-record", Some("unrecorded"), &["next"], "cli"),
        ("child", Some("child"), &["next"], "child"),
        ("root", Some("root"), &["next"], "root"),
        ("unrelated", Some("unrelated"), &["next"], "unrelated"),
        (
            "explicit-cli",
            Some("child"),
            &["--session", "cli", "next"],
            "cli",
        ),
        (
            "explicit-session",
            Some("child"),
            &["--session", "root", "next"],
            "root",
        ),
    ];
    for (name, id, args, expected) in cases {
        let repo = scratch_repo(&format!("cli-opencode-session-{name}"));
        let (code, started) = run(&repo, &["start", "Export rows"]);
        assert_eq!(code, 0, "{name}: {started}");
        let common = adlc::git::discover(&repo).unwrap().common_dir;
        adlc::state::record_root(&common, "root").unwrap();
        adlc::state::record_parent(&common, "child", "cli").unwrap();
        adlc::state::record_parent(&common, "unrelated", "other-holder").unwrap();
        let envs: Vec<(&str, &str)> = id
            .map(|value| ("OPENCODE_SESSION_ID", value))
            .into_iter()
            .collect();
        let (code, reply) = run_env(&repo, &envs, args);
        assert_eq!(code, 0, "{name}: {reply}");
        assert!(
            reply["instruction"]
                .as_str()
                .is_some_and(|text| text.contains("stub-one.md")),
            "{name}: {reply}"
        );
        assert!(reply["dispatch"].is_null(), "{name}: {reply}");
        let (code, status) = run(&repo, &["status"]);
        assert_eq!(code, 0, "{name}: {status}");
        assert_eq!(status["session"], expected, "{name}: {status}");
    }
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

/// `start` with no request text is the contract's `start` with no request: it reaches
/// ADLC, which checks the branch for unchecked commits. A branch with none is refused, not started.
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
            "When the owner asks in chat to stop the run, call confirm with kind stop and the run id, then relay their go-ahead verbatim in reply, or show the page that it returns. Otherwise the owner types adlc-next stop in their own terminal app. A command button in a chat app does not count."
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

struct StopYes;
impl adlc::stop::Confirm for StopYes {
    fn confirm(&mut self, _: &str) -> bool {
        true
    }
}

const LOOKUP_REPOSITORY: &str = "example/project";

/// A finished run with a certificate, a pull request record and a `build` step, ready for
/// `reopen`.
pub(crate) fn finished_certified_run(label: &str) -> (ListedRun, String) {
    let listed = listed_run(label, "Add a note", true);
    let folder = listed
        .repo
        .path()
        .join(format!(".adlc/changes/{}", listed.folder)); // adlc-lint-ignore run-data-reference -- The test builds a synthetic run folder to certify.
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("spec.md"), "# Spec\n").unwrap();
    support::git(listed.repo.path(), &["add", "-A"]);
    support::git(
        listed.repo.path(),
        &["commit", "-qm", "Certified synthetic change"],
    );
    let head = support::git(listed.repo.path(), &["rev-parse", "HEAD"]);
    let branch = support::git(listed.repo.path(), &["rev-parse", "--abbrev-ref", "HEAD"]);
    // The checks that passed before the certificate, so a round can run them again.
    for step in ["mutation", "review"] {
        let subject = adlc_evidence::subject(listed.repo.path(), "HEAD", None).unwrap();
        let statement = adlc_evidence::Statement {
            _type: adlc_evidence::STATEMENT_TYPE.into(),
            predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
            subject: vec![adlc_evidence::Subject {
                name: "change".into(),
                digest: subject,
            }],
            predicate: adlc_evidence::Predicate {
                eval: false,
                ticket: listed.run.clone(),
                step: step.into(),
                result: adlc_evidence::StepResult::Pass,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: adlc_evidence::Tool::this_build(),
                previous: None,
                time: adlc_evidence::timestamp(),
            },
        };
        adlc_evidence::append_local(
            listed.repo.path(),
            &listed.run,
            statement,
            &adlc_evidence::Signer::Unsigned,
        )
        .unwrap();
    }
    let signals = ["behavior-change".to_string()];
    let report = adlc_evidence::close_run(&adlc_evidence::CloseRun {
        repo: listed.repo.path(),
        ticket: &listed.run,
        branch: Some(&branch),
        signals: &signals,
        signer: &adlc_evidence::Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    assert_eq!(report.event, "certificate", "{report:?}");
    let dir = adlc::state::run_dir(&listed.common_dir, &listed.run);
    let mut st = adlc::state::load(&listed.common_dir, &listed.run).unwrap();
    st.status = adlc::state::RunStatus::Finished;
    adlc::state::save_atomic(&dir, &st).unwrap();
    std::fs::write(
        dir.join("signals.json"),
        json!({
            "base": null,
            "signals": [],
            "steps": ["build"],
            "notRun": [],
            "reviewers": [],
            "size": "full"
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("pull-request.json"),
        format!("{}\n", crate::feedback::record(&head)),
    )
    .unwrap();
    support::git(
        listed.repo.path(),
        &["remote", "add", "origin", "/local/project"],
    );
    (listed, head)
}

pub(crate) fn stub_reopen_feedback(server: &crate::pull_server::Server, head: &str) {
    let base = format!("/repos/{LOOKUP_REPOSITORY}");
    server.respond_path(
        &format!("{base}/pulls/7"),
        200,
        json!({
            "number": 7,
            "html_url": "https://github.com/example/project/pull/7",
            "state": "open",
            "merged": false,
            "user": {"login": "writer", "type": "User"},
            "head": {"sha": head}
        }),
    );
    server.respond_path(
        &format!("{base}/pulls/7/comments?per_page=100&page=1"),
        200,
        json!([{
            "id": 61,
            "user": {"login": "reader", "type": "User"},
            "author_association": "MEMBER",
            "body": "This branch is never taken.",
            "path": "src/lib.rs",
            "line": 3,
            "html_url": "https://github.com/example/project/pull/7#discussion_r61"
        }]),
    );
    server.respond_path(
        &format!("{base}/issues/7/comments?per_page=100&page=1"),
        200,
        json!([]),
    );
    server.respond_path(
        &format!("{base}/pulls/7/reviews?per_page=100&page=1"),
        200,
        json!([]),
    );
    server.respond_path(
        &format!("{base}/commits/{head}/check-runs?per_page=100"),
        200,
        json!({"total_count": 0, "check_runs": []}),
    );
    server.respond_path(
        &format!("{base}/commits/{head}/status?per_page=100"),
        200,
        json!({"state": "success", "total_count": 0, "statuses": []}),
    );
}

#[cfg(unix)]
#[test]
fn stop_finds_a_run_from_another_repository() {
    let listed = listed_run("cli-stop-other-repository", "Add a note", false);
    let other = scratch_repo("cli-stop-other-repository-target");
    let envs = [("ADLC_NEXT_REPOS", listed.list_text.as_str())];
    let Some(out) = terminal_run(
        &other,
        &envs,
        &["stop", "--json", "--run", &listed.run],
        "stop\n",
    ) else {
        return;
    };
    let reply = terminal_json(&out);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["run"], listed.run.as_str(), "{reply}");
    assert_eq!(reply["status"], "stopped", "{reply}");
    let text = terminal_text(&out);
    assert!(text.contains(&format!("Run: {}", listed.run)), "{text}");
    assert!(text.contains("Type stop to stop this run:"), "{text}");
}

#[cfg(unix)]
#[test]
fn stop_finds_a_run_from_outside_any_repository() {
    let listed = listed_run("cli-stop-outside-repository", "Add a note", false);
    let outside = adlc_conformance::fixture::outside_git_scratch("cli-stop-outside-target");
    let envs = [("ADLC_NEXT_REPOS", listed.list_text.as_str())];
    let Some(out) = terminal_run(
        &outside,
        &envs,
        &["stop", "--json", "--run", &listed.run],
        "stop\n",
    ) else {
        return;
    };
    let reply = terminal_json(&out);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["run"], listed.run.as_str(), "{reply}");
    assert_eq!(reply["status"], "stopped", "{reply}");
    let text = terminal_text(&out);
    assert!(text.contains(&format!("Run: {}", listed.run)), "{text}");
    assert!(text.contains("Type stop to stop this run:"), "{text}");
}

#[test]
fn read_verbs_find_a_run_from_another_repository() {
    let listed = listed_run("cli-read-verbs-other", "Add a note", true);
    let other = scratch_repo("cli-read-verbs-other-target");
    let envs = [("ADLC_NEXT_REPOS", listed.list_text.as_str())];

    let (code_a, status_a) = run_env(&listed.repo, &envs, &["--run", &listed.run, "status"]);
    assert_eq!(code_a, 0, "{status_a}");
    assert_eq!(status_a["ok"], true, "{status_a}");
    let (code_b, status_b) = run_env(&other, &envs, &["--run", &listed.run, "status"]);
    assert_eq!(code_b, 0, "{status_b}");
    assert_eq!(status_b["ok"], true, "{status_b}");
    for key in [
        "run",
        "folder",
        "handle",
        "step",
        "position",
        "waitingFor",
        "session",
        "status",
        "finished",
    ] {
        assert_eq!(status_b[key], status_a[key], "{key}: {status_b}");
    }

    let (code_a, why_a) = run_env(
        &listed.repo,
        &envs,
        &["--run", &listed.run, "why", "stub-one"],
    );
    assert_eq!(code_a, 0, "{why_a}");
    let (code_b, why_b) = run_env(&other, &envs, &["--run", &listed.run, "why", "stub-one"]);
    assert_eq!(code_b, 0, "{why_b}");
    assert_eq!(why_b, why_a);

    let out_a = cli_command(&listed.repo, &envs, &["report", "--run", &listed.run])
        .output()
        .unwrap();
    assert!(out_a.status.success(), "{out_a:?}");
    let report_a = String::from_utf8(out_a.stdout).unwrap();
    assert!(
        report_a.contains(&format!("run: {}", listed.run)),
        "{report_a}"
    );
    let out_b = cli_command(&other, &envs, &["report", "--run", &listed.run])
        .output()
        .unwrap();
    assert!(
        out_b.status.success(),
        "{}",
        String::from_utf8_lossy(&out_b.stdout)
    );
    let report_b = String::from_utf8(out_b.stdout).unwrap();
    assert_eq!(report_b, report_a);

    let out_a = cli_command(&listed.repo, &envs, &["artifacts", "--run", &listed.run])
        .output()
        .unwrap();
    assert!(out_a.status.success(), "{out_a:?}");
    let artifacts_a: Value = serde_json::from_slice(&out_a.stdout).unwrap();
    assert_eq!(artifacts_a["ok"], true, "{artifacts_a}");
    let out_b = cli_command(&other, &envs, &["artifacts", "--run", &listed.run])
        .output()
        .unwrap();
    assert!(
        out_b.status.success(),
        "{}",
        String::from_utf8_lossy(&out_b.stdout)
    );
    let artifacts_b: Value = serde_json::from_slice(&out_b.stdout).unwrap();
    assert_eq!(artifacts_b, artifacts_a);
}

#[cfg(unix)]
#[test]
fn resume_and_reopen_find_a_run_from_another_repository() {
    if adlc_conformance::test_env::skip_without_program(
        "terminal check",
        "script",
        &["--version"],
        "Install script (util-linux).",
    ) {
        return;
    }
    let listed = listed_run("cli-lookup-resume-other", "Add a note", true);
    let repo = adlc::git::discover(&listed.repo).unwrap();
    let stopped = adlc::stop::stop(&repo, Some(&listed.run), &mut StopYes).unwrap();
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let other = scratch_repo("cli-lookup-resume-other-target");
    let resume_envs = [("ADLC_NEXT_REPOS", listed.list_text.as_str())];
    let own = terminal_run(
        &listed.repo,
        &resume_envs,
        &["resume", "--run", &listed.run],
        "no\n",
    )
    .unwrap();
    let own_resume = terminal_json(&own);
    assert_eq!(
        own_resume["refusal"]["code"], "resume-cancelled",
        "{own_resume}"
    );

    let (finished, head) = finished_certified_run("cli-lookup-reopen-other");
    let server = crate::pull_server::Server::new();
    stub_reopen_feedback(&server, &head);
    let token = ["synthetic", "reopen", "read"].join("-");
    let reopen_envs = [
        ("ADLC_NEXT_REPOS", finished.list_text.as_str()),
        ("GITHUB_API_URL", server.url.as_str()),
        ("GITHUB_REPOSITORY", LOOKUP_REPOSITORY),
        ("GH_TOKEN", token.as_str()),
        ("ADLC_NEXT_GH", "/nonexistent/gh"),
    ];
    let own = terminal_run(
        &finished.repo,
        &reopen_envs,
        &["reopen", "--run", &finished.run, "review-comment-61"],
        "no\n",
    )
    .unwrap();
    let own_reopen = terminal_json(&own);
    assert_eq!(
        own_reopen["refusal"]["code"], "reopen-cancelled",
        "{own_reopen}"
    );

    let out = terminal_run(
        &other,
        &resume_envs,
        &["resume", "--run", &listed.run],
        "no\n",
    )
    .unwrap();
    let reply = terminal_json(&out);
    assert_eq!(reply, own_resume);
    let text = terminal_text(&out);
    assert!(text.contains(&format!("Run: {}", listed.run)), "{text}");
    assert!(text.contains("Stopped at step: stub-one"), "{text}");
    assert!(text.contains("Type resume to resume this run:"), "{text}");

    // The lookup enters the linked worktree that has the run's branch checked out.
    let run_branch = adlc::state::load(&listed.common_dir, &listed.run)
        .unwrap()
        .branch
        .unwrap();
    support::git(&listed.repo, &["switch", "-q", "-c", "lookup-side-branch"]);
    let linked = listed.repo.path().join("linked-worktree");
    support::git(
        &listed.repo,
        &[
            "worktree",
            "add",
            "-q",
            linked.to_str().unwrap(),
            &run_branch,
        ],
    );
    let out = terminal_run(
        &other,
        &resume_envs,
        &["resume", "--run", &listed.run],
        "no\n",
    )
    .unwrap();
    let reply = terminal_json(&out);
    assert_eq!(reply["refusal"]["code"], "resume-cancelled", "{reply}");
    let text = terminal_text(&out);
    let linked_top = linked.canonicalize().unwrap();
    assert!(
        text.contains(&format!("Checkout: {}", linked_top.display())),
        "{text}"
    );

    // With the run's branch checked out nowhere, the lookup falls back to the main worktree.
    support::git(&linked, &["checkout", "-q", "--detach"]);
    let out = terminal_run(
        &other,
        &resume_envs,
        &["resume", "--run", &listed.run],
        "no\n",
    )
    .unwrap();
    let reply = terminal_json(&out);
    assert_eq!(reply["refusal"]["code"], "resume-branch", "{reply}");

    let out = terminal_run(
        &other,
        &reopen_envs,
        &["reopen", "--run", &finished.run, "review-comment-61"],
        "no\n",
    )
    .unwrap();
    let reply = terminal_json(&out);
    assert_eq!(reply, own_reopen);
    let text = terminal_text(&out);
    assert!(
        text.contains(&format!(
            "Reopen run {} for feedback round 1.",
            finished.run
        )),
        "{text}"
    );
    assert!(text.contains("Type reopen to reopen this run:"), "{text}");
}

#[test]
fn unknown_run_names_the_places_searched() {
    let missing = "T-00000000000000000000000000";
    let other = scratch_repo("cli-unknown-run-places");
    let (_list_dir, _path, list_text) = repo_list("cli-unknown-run-places");
    let envs = [("ADLC_NEXT_REPOS", list_text.as_str())];

    let (code, reply) = run_env(&other, &envs, &["--run", missing, "status"]);
    assert_eq!(code, 1, "{reply}");
    assert_eq!(reply["refusal"]["code"], "unknown-run", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    let repo = adlc::git::discover(&other).unwrap();
    let top = repo.top.display().to_string();
    let common = repo.common_dir.display().to_string();
    assert!(
        message.contains(&top) || message.contains(&common),
        "{message}"
    );
    assert!(message.contains(&list_text), "{message}");

    let outside = adlc_conformance::fixture::outside_git_scratch("cli-unknown-run-places-outside");
    let (code, reply) = run_env(&outside, &envs, &["--run", missing, "status"]);
    assert_eq!(code, 1, "{reply}");
    assert_eq!(reply["refusal"]["code"], "unknown-run", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(message.contains(&list_text), "{message}");
}

#[test]
fn temporary_run_is_found_only_from_its_repository() {
    let repo = adlc_conformance::fixture::Scratch::temp("cli-lookup-temporary-repo");
    support::init_repo(repo.path());
    support::git(
        repo.path(),
        &["commit", "--allow-empty", "-qm", "Synthetic base"],
    );
    let state = adlc_conformance::target_scratch!("cli-lookup-temporary-state");
    let start = cli_command(repo.path(), &[], &["start", "Add a note"])
        .env_remove("ADLC_NEXT_REPOS")
        .env("XDG_STATE_HOME", state.path())
        .output()
        .unwrap();
    assert!(start.status.success(), "{start:?}");
    let started: Value = serde_json::from_slice(&start.stdout).unwrap();
    let run = started["run"].as_str().unwrap().to_owned();
    let common = adlc::git::discover(&repo).unwrap().common_dir;
    let personal = state.path().join("adlc/repos.json");
    let list_text = personal.to_str().unwrap().to_owned();
    if let Ok(text) = std::fs::read_to_string(&personal) {
        assert!(
            !text.contains(&common.display().to_string()),
            "the personal list kept the temporary repository: {text}"
        );
    }

    let own = cli_command(repo.path(), &[], &["--run", &run, "status"])
        .env_remove("ADLC_NEXT_REPOS")
        .env("XDG_STATE_HOME", state.path())
        .output()
        .unwrap();
    assert!(own.status.success(), "{own:?}");
    let own_reply: Value = serde_json::from_slice(&own.stdout).unwrap();
    assert_eq!(own_reply["ok"], true, "{own_reply}");
    assert_eq!(own_reply["run"], run.as_str(), "{own_reply}");

    let other = scratch_repo("cli-lookup-temporary-other");
    let out = cli_command(other.path(), &[], &["--run", &run, "status"])
        .env_remove("ADLC_NEXT_REPOS")
        .env("XDG_STATE_HOME", state.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["refusal"]["code"], "unknown-run", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(message.contains(&list_text), "{message}");
}

#[test]
fn lookup_leaves_the_other_run_folder_unchanged() {
    let listed = listed_run("cli-lookup-unchanged", "Add a note", true);
    let other = scratch_repo("cli-lookup-unchanged-target");
    let run_dir = adlc::state::run_dir(&listed.common_dir, &listed.run);
    // adlc-lint-ignore run-data-reference -- The test snapshots its synthetic run folder.
    let changes = listed.repo.path().join(".adlc/changes");
    let before_run = snapshot_tree(&run_dir);
    let before_changes = snapshot_tree(&changes);
    let envs = [("ADLC_NEXT_REPOS", listed.list_text.as_str())];
    let out = cli_command(&other, &envs, &["report", "--run", &listed.run])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains(&format!("run: {}", listed.run)), "{text}");
    assert_eq!(snapshot_tree(&run_dir), before_run);
    assert_eq!(snapshot_tree(&changes), before_changes);
}

#[test]
fn lookup_outside_the_repository_takes_only_a_run_id() {
    let listed = listed_run(
        "cli-lookup-id-only",
        "https://linear.app/acme/issue/ABC-12 Export rows",
        false,
    );
    let other = scratch_repo("cli-lookup-id-only-target");
    let envs = [("ADLC_NEXT_REPOS", listed.list_text.as_str())];
    let (code, reply) = run_env(&other, &envs, &["--run", &listed.run, "status"]);
    assert_eq!(code, 0, "{reply}");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["run"], listed.run.as_str(), "{reply}");
    let path = listed
        .repo
        .path()
        .join(format!(".adlc/changes/{}", listed.folder)); // adlc-lint-ignore run-data-reference -- The test uses a synthetic run path as a selector.
    for selector in ["ABC-12", listed.folder.as_str(), path.to_str().unwrap()] {
        let (code, reply) = run_env(&other, &envs, &["--run", selector, "status"]);
        assert_eq!(code, 1, "{selector}: {reply}");
        assert_eq!(reply["ok"], false, "{selector}: {reply}");
        let refusal = reply["refusal"]["code"].as_str().unwrap_or_default();
        assert!(
            matches!(refusal, "bad-request" | "unknown-run"),
            "{selector}: {reply}"
        );
    }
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
        adlc::conformance::AREAS,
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
    for area in adlc::conformance::AREAS {
        let replies = conformance(area, "{\"id\":\"probe\"}\n");
        assert_eq!(replies.len(), 1, "{area}");
        assert_eq!(replies[0]["id"], "probe", "{area}");
    }
    let error = adlc::conformance::run("x", &b""[..], Vec::new()).unwrap_err();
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
        old: std::cell::RefCell<PathBuf>,
        _scratch: adlc_conformance::fixture::Scratch,
    }

    impl Bed {
        fn new(name: &str) -> Self {
            Self::at(name, "install")
        }

        fn at(name: &str, install: &str) -> Self {
            let scratch = adlc_conformance::fixture::outside_git_scratch(&format!("update-{name}"));
            let root = scratch.path.clone();
            let fixtures = root.join("fixtures");
            for folder in [root.join(install), root.join("stubs"), root.join("tmp")] {
                fs::create_dir_all(folder).unwrap();
            }
            let installed = root.join(install).join("adlc-next");
            // Update runs gh from plain PATH, so a gh inside the checkout still runs.
            write_executable_in_checkout(&root.join("stubs/gh"), GH, 0o755);
            write_executable(&root.join("stubs/cargo"), CARGO, 0o755);
            let bed = Self {
                log: root.join("log"),
                root,
                installed,
                fixtures,
                old: std::cell::RefCell::new(PathBuf::from(BIN)),
                _scratch: scratch,
            };
            bed.reset_readable();
            bed
        }

        /// A copy of the binary that can run but cannot be read. Update cannot keep this build,
        /// so each row does not read and hash the 150 MB binary again. The kept build is covered
        /// by the update tests.
        fn unreadable_old(&self) -> PathBuf {
            use std::os::unix::fs::PermissionsExt;
            let shadow = self.root.join("unreadable-adlc-next");
            if !shadow.exists() {
                fs::copy(BIN, &shadow).unwrap();
                fs::set_permissions(&shadow, fs::Permissions::from_mode(0o111)).unwrap();
            }
            shadow
        }

        /// Returns the bed to its state before a row: the original binary on the installed path,
        /// the starting fixtures, an empty log and an empty temporary folder. The folder of kept
        /// builds stays, so a later row does not write the same binary again.
        fn reset_readable(&self) {
            self.reset_to(std::path::Path::new(BIN));
        }

        fn reset(&self) {
            self.reset_to(&self.unreadable_old());
        }

        fn reset_to(&self, old: &std::path::Path) {
            let _ = fs::remove_file(self.root.join("other-name"));
            let _ = fs::remove_file(&self.installed);
            // Update renames a new file over the installed one and never writes it in place.
            adlc_conformance::fixture::link_or_copy(old, &self.installed).unwrap();
            *self.old.borrow_mut() = old.to_path_buf();
            let _ = fs::remove_dir_all(&self.fixtures);
            fs::create_dir_all(self.fixtures.join("assets")).unwrap();
            write_executable(&self.fixtures.join("new-adlc-next"), NEW_BINARY, 0o755);
            fs::write(
                self.fixtures.join("commit.json"),
                format!(r#"{{"sha":"{COMMIT}","commit":{{"committer":{{"date":"2026-11-22T19:33:02Z"}}}}}}"#),
            )
            .unwrap();
            fs::write(&self.log, "").unwrap();
            let _ = fs::remove_dir_all(self.root.join("tmp"));
            fs::create_dir_all(self.root.join("tmp")).unwrap();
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

        /// [`Self::run_on_terminal`], starting ADLC by `program`.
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
            fs::read(&self.installed)
                .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains("new doctor ran"))
        }

        fn unchanged(&self) -> bool {
            use std::os::unix::fs::MetadataExt;
            let installed = fs::metadata(&self.installed).unwrap();
            let old = fs::metadata(&*self.old.borrow()).unwrap();
            installed.dev() == old.dev() && installed.ino() == old.ino()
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
    fn without_a_terminal_an_update_installs_or_refuses_its_target_without_a_question() {
        // (name, arguments, the version that a branch build reports, what the log shows, the
        // refusal). A newer release and a branch build install: the named target is the decision.
        // A core older than the running one refuses `update-older`, because nobody confirms the
        // step back, and names the owner's routes.
        let bed = Bed::new("agent");
        for (name, args, built, logged, refusal) in [
            (
                "agent-newest",
                vec!["update"],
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
            bed.reset();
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
        // An eval process never replaces the adlc-next binary that it measures.
        bed.reset();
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
    fn on_a_terminal_the_update_prompts_and_installs() {
        let bed = Bed::new("terminal");
        let version = env!("CARGO_PKG_VERSION");
        let tag = format!("v{version}");

        // The newest release: the prompt names the target and version, yes installs it and runs
        // its doctor, and the install leaves nothing in the temporary folder. This is the one
        // end-to-end install that keeps the readable old build.
        bed.reset_readable();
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

        // A named release installs; an unknown one refuses; an older one installs on the person's yes.
        for (name, args, release, installs, needle) in [
            (
                "named-unknown",
                vec!["update", "v8.0.0"],
                NEW_VERSION,
                false,
                "No release v8.0.0",
            ),
            (
                "named-older",
                vec!["update", "v0.0.1"],
                "0.0.1",
                true,
                "Install adlc-next v0.0.1 into",
            ),
        ] {
            bed.reset();
            let assets = bed.archive_release(release);
            bed.releases(&[(release, &assets)]);
            let Some(output) = bed.run_on_terminal(&args, "y\n") else {
                return;
            };
            let text = shown(&output);
            assert!(text.contains(needle), "{name}: {text}");
            if installs {
                assert_eq!(output.status.code(), Some(0), "{name}: {text}");
                assert!(bed.replaced(), "{name}: {text}");
            } else {
                assert_eq!(output.status.code(), Some(1), "{name}: {text}");
                assert!(bed.unchanged(), "{name}: {text}");
            }
        }

        // The older raw binary layout still installs.
        bed.reset();
        let assets = bed.raw_release(NEW_VERSION);
        bed.releases(&[(NEW_VERSION, &assets)]);
        let Some(output) = bed.run_on_terminal(&["update", "v9.9.9"], "y\n") else {
            return;
        };
        assert_eq!(output.status.code(), Some(0), "{}", shown(&output));
        assert!(bed.replaced());

        // The installed release installs again on yes or Enter, but not on no.
        for (name, input, again) in [
            ("same-yes", "Y\n", true),
            ("same-enter", "\n", true),
            ("same-no", "n\n", false),
        ] {
            bed.reset();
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
                "{name}: {text}"
            );
            assert_eq!(bed.replaced(), again, "{name}: {text}");
            assert_eq!(text.contains("Nothing changed."), !again, "{name}: {text}");
        }

        // A download that does not match its checksum changes nothing.
        bed.reset();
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

        // A release with no download for this computer refuses.
        bed.reset();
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

        // Update refuses under another program name.
        bed.reset();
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

        // `--yes` installs without a question for the newest release. Named releases and
        // branches are covered by the update tests and the terminal prompt table below.
        let (name, args) = ("yes-newest", vec!["update", "--yes"]);
        bed.reset();
        let assets = bed.archive_release(NEW_VERSION);
        bed.releases(&[(NEW_VERSION, &assets), ("0.0.1", &[])]);
        let Some(output) = bed.run_on_terminal(&args, "") else {
            return;
        };
        let text = shown(&output);
        assert_eq!(output.status.code(), Some(0), "{name}: {text}");
        assert!(!text.contains("[Y/n]"), "{name}: {text}");
        assert!(!text.contains("Nothing changed"), "{name}: {text}");
        assert!(bed.replaced(), "{name}: {text}");
        let log = bed.log();
        assert!(log.contains("new doctor ran"), "{name}: {log}");
        assert!(bed.temp_left().is_empty(), "{name}: {:?}", bed.temp_left());

        // `--yes` installs an older main build, in either argument order, on a terminal or not.
        for (name, args, on_terminal) in [
            ("main-yes-a", vec!["update", "main", "--yes"], true),
            ("main-yes-d", vec!["update", "--yes", "main"], false),
        ] {
            bed.reset();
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
            assert_eq!(output.status.code(), Some(0), "{name}: {text}");
            assert!(!text.contains("update-older"), "{name}: {text}");
            assert!(!text.contains("[Y/n]"), "{name}: {text}");
            assert!(bed.replaced(), "{name}: {text}");
            let log = bed.log();
            assert!(log.contains(&format!("--rev {COMMIT}")), "{name}: {log}");
            assert!(log.contains("new doctor ran"), "{name}: {log}");
        }

        // With `--yes`, an older release or a branch other than main still refuses `update-older`.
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
            bed.reset();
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
            assert_eq!(output.status.code(), Some(1), "{name}: {text}");
            assert!(text.contains("update-older"), "{name}: {text}");
            assert!(!text.contains("[Y/n]"), "{name}: {text}");
            assert!(bed.unchanged(), "{name}: {text}");
            let log = bed.log();
            assert!(log.contains(logged), "{name}: {log}");
            assert!(!log.contains("release download"), "{name}: {log}");
            assert!(!log.contains("doctor ran"), "{name}: {log}");
            assert!(bed.temp_left().is_empty(), "{name}: {:?}", bed.temp_left());
        }

        // A branch build on a terminal asks about the commit that it showed: an unknown answer asks
        // again, yes and Enter build that commit, and no builds nothing.
        for (name, input, builds, checks_commit) in [
            ("branch-yes", "maybe\nYES\n", true, true),
            ("branch-no", "No\n", false, false),
            ("branch-enter", "\n", true, false),
        ] {
            bed.reset();
            let Some(output) = bed.run_on_terminal(&["update", "main"], input) else {
                return;
            };
            let text = String::from_utf8_lossy(&output.stdout);
            assert_eq!(output.status.code(), Some(0), "{name}: {text}");
            if builds {
                assert!(!text.contains("Nothing changed."), "{name}: {text}");
                assert!(bed.log().contains("cargo install"), "{name}: {}", bed.log());
                assert!(bed.replaced(), "{name}: {text}");
            } else {
                assert!(text.contains("Nothing changed."), "{name}: {text}");
                assert!(
                    !bed.log().contains("cargo install"),
                    "{name}: {}",
                    bed.log()
                );
                assert!(bed.unchanged(), "{name}: {text}");
            }
            if checks_commit {
                assert!(
                    text.contains("Install adlc-next from branch main at 01234567 (2026-11-22 19:33 UTC)?\r\nThis builds code that may not be reviewed. [Y/n]"),
                    "{name}: {text}"
                );
                assert!(text.contains("Answer y or n."), "{name}: {text}");
                let log = bed.log();
                assert!(log.contains(&format!("--rev {COMMIT}")), "{name}: {log}");
                assert!(
                    log.contains("--locked --git https://github.com/mentimeter/adlc-next"),
                    "{name}: {log}"
                );
                assert!(
                    log.contains(&format!("build env main {COMMIT} 1795375982")),
                    "{name}: {log}"
                );
                assert!(log.contains("new doctor ran"), "{name}: {log}");
            }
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
    // ADLC drains the input, so the whole write succeeds.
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
    // The shell starts ADLC with a stdin that never ends, prints its pid and exits.
    let script = r#"sleep 20 > "$1" 2>/dev/null & "$2" hook stop < "$1" > /dev/null 2>&1 & echo $!; sleep 1"#;
    // The shell gives ADLC its whole environment, so it starts with an empty one.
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
    assert!(gone, "ADLC kept running after its parent died");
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
    // so the adlc-next process that it becomes starts with a parent that is already gone. It keeps its pid.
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
        None => panic!("ADLC did not start or ended without its stop message: {text:?}"),
        Some(parent) if parent == "1" => {
            panic!("ADLC kept running although its parent was gone when it started")
        }
        // Another reaper keeps ADLC's parent alive, so ADLC has nothing to stop for.
        Some(_) if !in_ci => {}
        Some(parent) => panic!("ADLC was adopted by process {parent}, not by process 1"),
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
