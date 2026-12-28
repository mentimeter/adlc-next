//! Drive the Claude Code adapter: each hook step runs `node adapters/claude-code/hook.mjs`,
//! which runs `adlc-next hook`, as Claude Code would. Command line steps run the binary; git steps set up the repository.
//! MCP steps start `adlc-next mcp` and call its `adlc_next` tool, as Claude Code would.
//! Doctor steps run `adlc-next doctor` and read one of its lines.
use crate::core;
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The most vectors that run at the same time.
const MAX_WORKERS: usize = 8;

const RUN_STATE: &str = ".git/adlc-next/runs/T-01J0000000000000000000000A/state.json";

/// Runs every vector of `adapter/claude-code.jsonl` that `select` keeps.
pub fn run_vectors(bin: &Path, scratch_base: &Path, select: impl Fn(&Value) -> bool) {
    if crate::test_env::skip_without_program(
        "adapter_claude_code",
        "node",
        &["--version"],
        "Install Node 24.",
    ) {
        return;
    }
    let shim = crate::vectors::repo_root().join("adapters/claude-code/hook.mjs");
    let cases: Vec<_> = crate::vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .into_iter()
        .filter(|case| select(&case.value))
        .collect();
    assert!(!cases.is_empty(), "no Claude Code vectors selected");
    // Each vector has its own scratch folder and repository. No step sets a variable of this
    // process or opens a fixed port, and the only file a step writes outside its scratch folder
    // has a name unique to its process. So the vectors run side by side. Each worker takes the
    // next vector.
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MAX_WORKERS)
        .min(cases.len());
    let next = AtomicUsize::new(0);
    let mut errors: Vec<(usize, String)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut found = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(case) = cases.get(index) else {
                            return found;
                        };
                        if let Some(problem) = run_case(case, bin, &shim, scratch_base) {
                            found.push((index, problem));
                        }
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| {
                // A panic in a worker fails the test with the worker's own message.
                handle
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    // The report lists the problems in vector order, whichever worker found them.
    errors.sort_by_key(|(index, _)| *index);
    let errors: Vec<String> = errors.into_iter().map(|(_, problem)| problem).collect();
    assert!(
        errors.is_empty(),
        "{} problems in {} vectors:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
}

/// Runs one vector in a new scratch folder under `scratch_base`, and returns its first problem.
fn run_case(
    case: &crate::vectors::Case,
    bin: &Path,
    shim: &Path,
    scratch_base: &Path,
) -> Option<String> {
    let scratch = crate::fixture::Scratch::new(scratch_base, "claude-code").unwrap();
    let cwd = &scratch.path;
    git(cwd, &["init", "--quiet", "--initial-branch=master"]);
    let missing = case.value["binary"] == "missing";
    if missing && case.value["setup"] == "open-run" {
        let state = cwd.join(RUN_STATE);
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(state, r#"{"status":"open"}"#).unwrap();
    }
    let core_bin = if missing {
        cwd.join("no-such-binary")
    } else {
        bin.to_path_buf()
    };
    for (path, text) in case.value["files"].as_object().into_iter().flatten() {
        let path = cwd.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text.as_str().unwrap()).unwrap();
    }
    // Outside the work tree, so the start finds a clean tree.
    let env_file = cwd.join(".git/claude-env.sh");
    let mut started: Vec<(String, PathBuf)> = Vec::new();
    for (index, step) in case
        .get("steps")
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let at = format!("{} step {index}", case.at());
        let problem = if let Some(event) = step["hook"].as_str() {
            let result = hook_step(shim, &core_bin, cwd, &env_file, event, step);
            if result.is_ok()
                && event == "session-start"
                && let Some(session) = step["input"]["session_id"].as_str()
                && let Some(common) = git_common_dir(cwd)
            {
                started.push((session.to_string(), common));
            }
            result
        } else if step.get("mcp").is_some() {
            mcp_step(bin, cwd, step, &started)
        } else if step.get("doctor").is_some() {
            doctor_step(bin, cwd, step)
        } else if let Some(args) = step["git"].as_array() {
            let args: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
            git(cwd, &args);
            Ok(())
        } else {
            cli_step(bin, cwd, step, &started)
        };
        if let Err(problem) = problem {
            return Some(format!("{at}: {problem}"));
        }
    }
    None
}

fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git is needed for the Claude Code checks");
    assert!(output.status.success(), "{output:?}");
}

fn includes(text: &str, expect: &Value, field: &str) -> Result<(), String> {
    for part in expect[field].as_array().into_iter().flatten() {
        let part = part.as_str().unwrap();
        if !text.contains(part) {
            return Err(format!("{field}: {part:?} is not in {text:?}"));
        }
    }
    Ok(())
}

/// The step's `env`, with `{scratch}` replaced by the scratch folder.
fn step_env(step: &Value, cwd: &Path) -> Vec<(String, String)> {
    step["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| {
            let value = value.as_str().unwrap();
            (
                name.clone(),
                value.replace("{scratch}", &cwd.to_string_lossy()),
            )
        })
        .collect()
}

/// The shared Git folder of the repository that holds `folder`.
fn git_common_dir(folder: &Path) -> Option<PathBuf> {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["rev-parse", "--git-common-dir"])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .and_then(|dir| {
            let path = PathBuf::from(dir);
            let path = if path.is_absolute() {
                path
            } else {
                folder.join(path)
            };
            path.canonicalize().ok()
        })
}

/// Whether `session` or its parent has a session-start record in the repository of `folder`.
fn recorded_session(started: &[(String, PathBuf)], session: &str, folder: &Path) -> bool {
    let Some(common) = git_common_dir(folder) else {
        return false;
    };
    let base = session.split_once(':').map_or(session, |(base, _)| base);
    started
        .iter()
        .any(|(id, dir)| *dir == common && (id == session || id == base))
}

/// An isolated command for a process that Claude Code starts. A route variable must match the
/// session-start record, so a process in a session without that record drops the test runner's
/// `ADLC_NEXT_NOTIFIER`. Without it, a run that stops or finishes on macOS falls back to
/// `osascript` and shows a real desktop notification. Hook processes and processes in a
/// recorded session keep it. A step's `env` can still set it.
fn claude_command(
    program: impl AsRef<std::ffi::OsStr>,
    keep_notifier: bool,
) -> std::process::Command {
    let mut command = core::isolated_command(program);
    if !keep_notifier {
        command.env_remove("ADLC_NEXT_NOTIFIER");
    }
    command
}

fn hook_step(
    shim: &Path,
    core_bin: &Path,
    cwd: &Path,
    env_file: &Path,
    event: &str,
    step: &Value,
) -> Result<(), String> {
    let mut child = claude_command("node", true)
        .arg(shim)
        .arg(event)
        .current_dir(cwd)
        .env("ADLC_NEXT_BIN", core_bin)
        .env("CLAUDE_PROJECT_DIR", cwd)
        .env("CLAUDE_ENV_FILE", env_file)
        // What Claude Code itself was started with.
        .envs(step_env(step, cwd))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start node: {e}"))?;
    // `{scratch}` in the input is the scratch folder, as in `env`.
    let folder = Value::from(cwd.to_string_lossy()).to_string();
    let input = step["input"]
        .to_string()
        .replace("{scratch}", folder.trim_matches('"'));
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.code() != Some(0) {
        return Err(format!(
            "the hook exited with {}; stderr: {stderr}",
            output.status
        ));
    }
    let expect = &step["expect"];
    let reply = || {
        serde_json::from_str::<Value>(&stdout)
            .map_err(|e| format!("stdout is not JSON ({e}): {stdout:?}"))
    };
    match expect["output"].as_str().unwrap() {
        "silent" if stdout.is_empty() => {}
        "silent" => return Err(format!("expected no output, got {stdout:?}")),
        "deny" => {
            if reply()?["hookSpecificOutput"]["permissionDecision"] != "deny" {
                return Err(format!("expected a deny decision, got {stdout:?}"));
            }
        }
        "block" => {
            if reply()?["decision"] != "block" {
                return Err(format!("expected a block decision, got {stdout:?}"));
            }
        }
        // A message for the person alone, with no decision: the call passes.
        "message" => {
            let reply = reply()?;
            let keys: Vec<_> = reply
                .as_object()
                .into_iter()
                .flat_map(|o| o.keys())
                .collect();
            if keys != ["systemMessage"] || !reply["systemMessage"].is_string() {
                return Err(format!("expected only a message, got {stdout:?}"));
            }
        }
        _ => {
            if !reply()?["hookSpecificOutput"]["additionalContext"].is_string() {
                return Err(format!("expected session context, got {stdout:?}"));
            }
        }
    }
    includes(&stdout, expect, "includes")?;
    for part in expect["excludes"].as_array().into_iter().flatten() {
        let part = part.as_str().unwrap();
        if stdout.contains(part) {
            return Err(format!("excludes: {part:?} is in {stdout:?}"));
        }
    }
    let env = std::fs::read_to_string(env_file).unwrap_or_default();
    includes(&env, expect, "envIncludes")
}

/// Runs the binary in the repository, or in the step's `cwd` folder below it.
fn cli_step(
    bin: &Path,
    cwd: &Path,
    step: &Value,
    started: &[(String, PathBuf)],
) -> Result<(), String> {
    let session = step["session"].as_str().unwrap();
    let folder = step["cwd"]
        .as_str()
        .map_or_else(|| cwd.to_path_buf(), |dir| cwd.join(dir));
    let keep_notifier = step["claude"] != true || recorded_session(started, session, &folder);
    let mut command = claude_command(bin, keep_notifier);
    command.current_dir(folder).stdin(Stdio::null());
    if step["claude"] == true {
        // What the session-start hook leaves for later shell commands. The hook runs with
        // the repository as the project folder.
        let project = cwd.canonicalize().map_err(|e| e.to_string())?;
        command
            .env("ADLC_NEXT_HARNESS", "claude-code")
            .env("ADLC_NEXT_SESSION", session)
            .env("ADLC_NEXT_PROJECT", project);
    } else {
        command.args(["--session", session]);
    }
    // The step's `env` comes last, so a vector can change what the hook left.
    command.envs(step_env(step, cwd));
    let args: Vec<&str> = step["cli"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    let output = command
        .args(&args)
        .output()
        .map_err(|e| format!("cannot run {}: {e}", bin.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let reply: Value = serde_json::from_str(&stdout).map_err(|e| {
        format!(
            "the reply is not JSON ({e}): {stdout:?}; stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })?;
    let expect = &step["expect"];
    if reply["ok"] != expect["ok"] {
        return Err(format!("ok should be {}: {reply}", expect["ok"]));
    }
    for part in expect["excludes"].as_array().into_iter().flatten() {
        let part = part.as_str().unwrap();
        if stdout.contains(part) {
            return Err(format!("excludes: {part:?} is in {stdout:?}"));
        }
    }
    includes(&stdout, expect, "includes")
}

/// Starts `adlc-next mcp`, initializes it, and calls its `adlc_next` tool with the step's
/// `mcp` arguments. The tool result's text is ADLC's reply.
fn mcp_step(
    bin: &Path,
    cwd: &Path,
    step: &Value,
    started: &[(String, PathBuf)],
) -> Result<(), String> {
    let session = step["mcp"]["session"].as_str().unwrap_or_default();
    let mut child = claude_command(bin, recorded_session(started, session, cwd))
        .arg("mcp")
        .current_dir(cwd)
        .env("CLAUDE_PROJECT_DIR", cwd)
        // The adapter's server entry sets the harness.
        .env("ADLC_NEXT_HARNESS", "claude-code")
        // What Claude Code itself was started with, or what an `env` entry of the server adds.
        .envs(step_env(step, cwd))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {} mcp: {e}", bin.display()))?;
    let messages = [
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"conformance","version":"0"}}}),
        serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"adlc_next","arguments":step["mcp"]}}),
    ];
    let input: String = messages.iter().map(|m| format!("{m}\n")).collect();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let expect = &step["expect"];
    if expect.get("exitIncludes").is_some() {
        // The server must refuse to start, and say why.
        if output.status.success() || !stdout.trim().is_empty() {
            return Err(format!(
                "the server should refuse to start, but exited with {} and printed {stdout:?}",
                output.status
            ));
        }
        return includes(
            &String::from_utf8_lossy(&output.stderr),
            expect,
            "exitIncludes",
        );
    }
    let call = stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|reply| reply["id"] == 2)
        .ok_or_else(|| {
            format!(
                "no tools/call reply in {stdout:?}; stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        })?;
    let text = call["result"]["content"][0]["text"]
        .as_str()
        .ok_or_else(|| format!("the tools/call reply has no text: {call}"))?;
    let reply: Value = serde_json::from_str(text)
        .map_err(|e| format!("the tool text is not JSON ({e}): {text:?}"))?;
    let expect = &step["expect"];
    if reply["ok"] != expect["ok"] {
        return Err(format!("ok should be {}: {reply}", expect["ok"]));
    }
    if let Some(is_error) = expect.get("isError")
        && call["result"]["isError"] != *is_error
    {
        return Err(format!("isError should be {is_error}: {call}"));
    }
    includes(text, expect, "includes")
}

/// Runs `adlc-next doctor` in the repository with the step's `env`, and checks the line that
/// starts with `expect.line`. Doctor's exit code is not checked: other lines may fail.
fn doctor_step(bin: &Path, cwd: &Path, step: &Value) -> Result<(), String> {
    let mut command = claude_command(bin, false);
    command
        .arg("doctor")
        .current_dir(cwd)
        .stdin(Stdio::null())
        // The step's env says whether this is a Claude Code cloud session, not the test runner's.
        .env_remove("CLAUDE_CODE_REMOTE")
        .env_remove("CLAUDE_CONFIG_DIR")
        .envs(step_env(step, cwd));
    let output = command
        .output()
        .map_err(|e| format!("cannot run {} doctor: {e}", bin.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let expect = &step["expect"];
    let prefix = expect["line"].as_str().unwrap();
    let line = stdout
        .lines()
        .find(|line| line.starts_with(prefix))
        .ok_or_else(|| format!("no {prefix:?} line in {stdout:?}"))?;
    for part in expect["excludes"].as_array().into_iter().flatten() {
        let part = part.as_str().unwrap();
        if line.contains(part) {
            return Err(format!("excludes: {part:?} is in {line:?}"));
        }
    }
    includes(line, expect, "includes")
}
