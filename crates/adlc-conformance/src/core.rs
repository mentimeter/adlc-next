//! Running the `adlc-next` binary that `ADLC_NEXT_BIN` names.
//!
//! The binary is driven in two ways (see `conformance/README.md`):
//!
//! - `adlc-next conformance <area>`: JSON Lines in, one reply line per
//!   input line, in order. This entry point exists for the suite.
//! - `adlc-next serve`: the long-lived mode of contract section 7.3, one
//!   request and one final reply at a time, with an optional budget line.

use serde_json::Value;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

/// The environment variable that names the binary under test.
pub const BIN_ENV: &str = "ADLC_NEXT_BIN";

/// A curl for a normal binary in a test. A normal binary sends the key only over HTTPS and
/// passes `--proto =https`. This program rewrites `https://127.0.0.1:` URLs to plain HTTP for
/// a loopback stub, allows HTTP for that call, and passes everything else to `curl`. It is
/// compiled with `rustc` into `dir`.
pub fn loopback_curl(dir: &Path) -> PathBuf {
    let source = dir.join("loopback_curl.rs");
    let program = dir.join(format!("loopback_curl{}", std::env::consts::EXE_SUFFIX));
    if program.is_file() {
        return program;
    }
    std::fs::write(
        &source,
        r#"fn main() {
    let args = std::env::args_os().skip(1).map(|arg| {
        let text = arg.to_string_lossy();
        if let Some(rest) = text.strip_prefix("https://127.0.0.1:") {
            format!("http://127.0.0.1:{rest}").into()
        } else if text == "=https" {
            "=http,https".into()
        } else {
            arg
        }
    });
    let status = std::process::Command::new("curl").args(args).status().unwrap();
    std::process::exit(status.code().unwrap_or(1));
}"#,
    )
    .expect("cannot write the loopback curl source");
    let output = Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(&program)
        .output()
        .expect("rustc is needed to build the loopback curl");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    program
}

/// The gateway variables that send a normal binary to the loopback stub at `http_url`: the
/// HTTPS spelling of the URL, and [`loopback_curl`] built in `dir`.
pub fn loopback_gateway(dir: &Path, http_url: &str) -> [(&'static str, String); 2] {
    [
        (
            "ADLC_AI_GATEWAY_URL",
            http_url.replacen("http://", "https://", 1),
        ),
        (
            "ADLC_CURL",
            loopback_curl(dir).to_string_lossy().into_owned(),
        ),
    ]
}

/// Starts test children without inherited provider settings, run overrides or
/// global git config, with personal settings, repository registration and OpenCode discovery
/// disabled by default.
/// Set loopback provider fixtures explicitly on the returned command.
pub fn isolated_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    crate::test_env::isolate_git_config(&mut command);
    isolated_defaults(&mut command);
    for name in [
        "AI_GATEWAY_API_KEY",
        "ADLC_JUDGE_URL",
        "ADLC_JUDGE_API_KEY",
        "ADLC_JUDGE_MODEL",
        "ADLC_AI_GATEWAY_URL",
        "ADLC_CURL",
        // GitHub route variables: a developer's or CI runner's values must not reach a child.
        "ADLC_NEXT_GH",
        "GH_HOST",
        "GH_CONFIG_DIR",
        "GITHUB_API_URL",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
        "ADLC_NEXT_STEP_TABLE",
        "ADLC_NEXT_EVAL",
        "ADLC_NEXT_GRANT",
        "ADLC_NEXT_CARGO_TEST_WRAPPER",
        // A process that a forward to a kept build started never forwards again.
        "ADLC_NEXT_FORWARDED",
        // A developer may run the suite inside Claude Code.
        "ADLC_NEXT_HARNESS",
        "ADLC_NEXT_SESSION",
        "ADLC_NEXT_HARNESS_MODEL",
        "ADLC_NEXT_PROJECT",
        "CLAUDE_ENV_FILE",
        "CLAUDE_PROJECT_DIR",
        "CLAUDECODE",
        "CLAUDE_CODE_REMOTE",
        "CLAUDE_CODE_SESSION_ID",
        "OPENCODE_SESSION_ID",
        // Inside OpenChamber, ADLC leaves the worktree of a hand-off to OpenChamber.
        "OPENCHAMBER_RUNTIME",
        // A developer may share one Cargo target folder outside the checkout. Fixture repositories
        // then build in it, reuse each other's builds, and doctor warns about it.
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
    ] {
        command.env_remove(name);
    }
    command
}

/// The variables of the test process that [`clean_command`] passes on. A program needs them to
/// start, to find other programs and to make temporary files, on Unix and on Windows.
/// `ADLC_NEXT_NOTIFIER` is the program that nextest gives every test process in place of a desktop
/// notification. A core that a child starts must get it too, or the test shows a notification.
const PASSED_ON: [&str; 14] = [
    "PATH",
    "HOME",
    "TMPDIR",
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "SYSTEMDRIVE",
    "ADLC_NEXT_NOTIFIER",
];

/// Starts a test child with an empty environment, plus [`PASSED_ON`] and the defaults of
/// [`isolated_command`]. Use it for a child that starts the OpenCode driver, which starts a core
/// of its own: the driver gives that core its whole environment.
///
/// No other variable of the test process reaches the child or the programs that it starts. A
/// developer can run the suite inside an agent session, which sets the harness and session
/// variables and can add git config with `GIT_CONFIG_COUNT`. Each of them changes what the nested
/// core does. Set what the child needs on the returned command.
pub fn clean_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.env_clear();
    for name in PASSED_ON {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    // A parent test that chose the git config of this process hands it on, as
    // `isolate_git_config` keeps it.
    if std::env::var_os(crate::test_env::GIT_CONFIG_FROM_PARENT).is_some_and(|value| value == "1") {
        for name in [
            crate::test_env::GIT_CONFIG_FROM_PARENT,
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_NOSYSTEM",
            "XDG_CONFIG_HOME",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
    }
    crate::test_env::isolate_git_config(&mut command);
    isolated_defaults(&mut command);
    command
}

/// The outcome of a test command.
pub struct Outcome {
    pub passed: bool,
    /// Standard output and error, for messages.
    pub output: String,
}

/// Runs a test command of a vector in `dir`, with build output in
/// `target_dir`. Only `cargo test …` is accepted, so a vector cannot run any
/// other program. It runs the cargo that runs this suite, with the words
/// after `cargo` as separate arguments and no shell.
pub fn run_test_command(command: &str, dir: &Path, target_dir: &Path) -> Result<Outcome, String> {
    let words: Vec<&str> = command.split_whitespace().collect();
    let ["cargo", "test", args @ ..] = words.as_slice() else {
        return Err(format!(
            "test command {command:?} is not `cargo test …`; the Rust test repository runs only cargo test"
        ));
    };
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = isolated_command(&cargo)
        .arg("test")
        .args(args)
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", target_dir)
        .output()
        .map_err(|e| format!("cannot run {command:?} in {}: {e}", dir.display()))?;
    Ok(Outcome {
        passed: output.status.success(),
        output: format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    })
}

/// The proxy that git in a test child uses for `https://github.com/`: a loopback port where
/// nothing listens, so each connection fails at once.
const OFFLINE_GITHUB_PROXY: &str = "http://127.0.0.1:9";

/// Turns off personal settings, repository registration and OpenCode discovery in a test child,
/// and keeps its git off the real GitHub.
fn isolated_defaults(command: &mut Command) {
    command.env("ADLC_NEXT_SETTINGS", "");
    command.env("ADLC_NEXT_REPOS", "");
    // Fixture repositories name synthetic origins on github.com. Without this, each push,
    // probe and `ls-remote` of ADLC goes to the real host. On a slow network one such call
    // can take ADLC's whole network limit of 30 s, and the test's reply budget with it.
    // The proxy is git config for that host only, so a loopback server and ADLC's route
    // pin, which reads the proxy variables, are not changed. A test that sets
    // `GIT_CONFIG_COUNT` itself replaces this entry.
    command
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "http.https://github.com/.proxy")
        .env("GIT_CONFIG_VALUE_0", OFFLINE_GITHUB_PROXY);
    // A state folder that does not exist keeps a developer's running OpenCode
    // server, found through its registration file there, out of test runs.
    command.env(
        "XDG_STATE_HOME",
        // scratch: allow: this folder is never created.
        std::env::temp_dir().join(format!("adlc-isolated-state-{}", std::process::id())),
    );
}

/// The binary under test, or `None` when `ADLC_NEXT_BIN` is unset or empty.
///
/// When it is `None`, this prints `skipped: ADLC_NEXT_BIN not set` and the
/// test's name. The line goes straight to the process's standard error, not
/// through `eprintln!`, so the test harness does not capture it and it shows
/// in a plain `cargo test`.
/// Approves the plan of `run` in `repo` as the owner does in a terminal: `adlc-next approve
/// --run <run>` under a pseudo-terminal, with the builtin step table, answering `approve`. A
/// `full` or `deep` run waits for this approval before `test-first` (contract §6). Panics when
/// the command fails.
pub fn approve_in_terminal(bin: &Path, repo: &Path, run: &str) {
    let mut command = isolated_command("script");
    command
        .current_dir(repo)
        .env("ADLC_NEXT_STEP_TABLE", "builtin");
    if cfg!(target_os = "macos") {
        command
            .arg("-q")
            .arg("/dev/null")
            .arg(bin)
            .args(["approve", "--run", run]);
    } else {
        command
            .args([
                "-q",
                "-e",
                "-c",
                "\"$ADLC_TEST_BIN\" approve --run \"$ADLC_TEST_RUN\"",
                "/dev/null",
            ])
            .env("ADLC_TEST_BIN", bin)
            .env("ADLC_TEST_RUN", run);
    }
    let output = crate::terminal::output_with_open_stdin(
        &mut command,
        b"approve\n",
        crate::terminal::TERMINAL_DEADLINE,
    );
    assert!(output.status.success(), "{output:?}");
}

/// Approves the plan that `packet` asks about, for `run` in `repo`. On Unix it types `approve`
/// in a terminal. On Windows, which has no `script`, it relays the owner's approval through
/// `approve(op, fields)`, the `serve` call that the agent makes on the owner's behalf.
pub fn approve_plan(
    bin: &Path,
    repo: &Path,
    run: &str,
    packet: &Value,
    mut approve: impl FnMut(&str, Value) -> Value,
) {
    if cfg!(unix) {
        approve_in_terminal(bin, repo, run);
        return;
    }
    let id = packet["questions"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the plan approval packet has no question id: {packet}"));
    let reply = approve(
        "approve",
        serde_json::json!({"question": id, "reply": "approve"}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
}

pub fn bin_or_skip(test: &str) -> Option<PathBuf> {
    match std::env::var_os(BIN_ENV) {
        Some(value) if !value.is_empty() => Some(PathBuf::from(value)),
        _ => {
            say(&format!(
                "skipped: {BIN_ENV} not set ({test}). Set it to an adlc-next binary to run this check."
            ));
            None
        }
    }
}

/// Writes one line to standard error, past the test harness's capture.
pub fn say(line: &str) {
    let mut err = std::io::stderr().lock();
    // A failed write to stderr leaves nothing useful to do.
    let _ = writeln!(err, "{line}");
}

fn spawn(
    bin: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    env: Option<(&str, &OsStr)>,
) -> Result<Child, String> {
    spawn_command(isolated_command(bin), bin, args, cwd, env)
}

fn spawn_command(
    mut command: Command,
    bin: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    env: Option<(&str, &OsStr)>,
) -> Result<Child, String> {
    command
        .args(args.iter().map(OsStr::new))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    if let Some((key, value)) = env {
        command.env(key, value);
    }
    command.spawn().map_err(|e| {
        format!(
            "{BIN_ENV}={}: cannot start `{}`: {e}. Point {BIN_ENV} at an adlc-next binary, or unset it to skip.",
            bin.display(),
            args.join(" ")
        )
    })
}

/// Reads a pipe to its end on another thread.
fn drain<R: Read + Send + 'static>(mut pipe: R) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut text = String::new();
        let _ = pipe.read_to_string(&mut text);
        text
    })
}

/// Runs `bin args`, writes one JSON line per input, and returns one parsed
/// reply per input. Fails when the binary does not finish within `timeout`,
/// exits with an error, or answers with a different number of lines.
pub fn run_jsonl(
    bin: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    inputs: &[Value],
    timeout: Duration,
) -> Result<Vec<Value>, String> {
    run_jsonl_env(bin, args, cwd, inputs, timeout, None)
}

pub fn run_jsonl_env(
    bin: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    inputs: &[Value],
    timeout: Duration,
    env: Option<(&str, &OsStr)>,
) -> Result<Vec<Value>, String> {
    let command = isolated_command(bin);
    run_jsonl_command(command, bin, args, cwd, inputs, timeout, env)
}

/// [`run_jsonl_env`] for a child that starts with an empty environment: see [`clean_command`].
pub fn run_jsonl_clean_env(
    bin: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    inputs: &[Value],
    timeout: Duration,
    env: Option<(&str, &OsStr)>,
) -> Result<Vec<Value>, String> {
    let command = clean_command(bin);
    run_jsonl_command(command, bin, args, cwd, inputs, timeout, env)
}

fn run_jsonl_command(
    command: Command,
    bin: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    inputs: &[Value],
    timeout: Duration,
    env: Option<(&str, &OsStr)>,
) -> Result<Vec<Value>, String> {
    // Pass test-only overrides to the child, never mutate the test process environment.
    let mut child = spawn_command(command, bin, args, cwd, env)?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = drain(child.stdout.take().ok_or("no stdout")?);
    let stderr = drain(child.stderr.take().ok_or("no stderr")?);
    let mut payload = String::new();
    for input in inputs {
        payload.push_str(&input.to_string());
        payload.push('\n');
    }
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(payload.as_bytes());
        // Dropping stdin closes it, which ends the input.
    });
    let status = wait(&mut child, timeout).map_err(|e| format!("`{}`: {e}", args.join(" ")))?;
    let _ = writer.join();
    let out = stdout.join().unwrap_or_default();
    let err = stderr.join().unwrap_or_default();
    if !status.success() {
        return Err(format!(
            "`{}` exited with {status}. Its stderr:\n{err}",
            args.join(" ")
        ));
    }
    let replies: Vec<Value> = out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| format!("reply is not JSON ({e}): {l}")))
        .collect::<Result<_, _>>()?;
    if replies.len() != inputs.len() {
        return Err(format!(
            "`{}` answered {} lines for {} inputs; it must answer one line per input. Its stderr:\n{err}",
            args.join(" "),
            replies.len(),
            inputs.len()
        ));
    }
    Ok(replies)
}

fn wait(child: &mut Child, timeout: Duration) -> Result<std::process::ExitStatus, String> {
    let deadline = adlc_base::clock::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if adlc_base::clock::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "did not finish within {} s; killed",
                    timeout.as_secs()
                ));
            }
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
                let pause = adlc_base::clock::poll_slice(Duration::from_millis(20).min(remaining));
                thread::sleep(pause);
            }
            Err(e) => return Err(format!("cannot wait for the binary: {e}")),
        }
    }
}

/// A running `adlc-next serve`.
pub struct Serve {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
}

impl Serve {
    /// Starts `bin serve` in `cwd`.
    pub fn start(bin: &Path, cwd: &Path) -> Result<Self, String> {
        let child = spawn(bin, &["serve"], Some(cwd), None)?;
        Self::from_owned_child(child)
    }

    /// Starts `serve` with explicit child-only environment overrides.
    pub fn start_with_env(bin: &Path, cwd: &Path, env: &[(&str, &str)]) -> Result<Self, String> {
        let child = isolated_command(bin)
            .arg("serve")
            .current_dir(cwd)
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Cannot start serve: {e}. Check the binary path."))?;
        Self::from_owned_child(child)
    }

    fn from_owned_child(mut child: Child) -> Result<Self, String> {
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or("no stdout")?;
        // Stderr is drained so a chatty binary cannot block on a full pipe.
        if let Some(stderr) = child.stderr.take() {
            drain(stderr);
        }
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            lines,
        })
    }

    /// Writes one line and returns the next reply line, parsed.
    pub fn ask(&mut self, line: &str, timeout: Duration) -> Result<Value, String> {
        let stdin = self.stdin.as_mut().ok_or("stdin is closed")?;
        writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("cannot write to `serve`: {e}"))?;
        self.read_reply(timeout)
    }

    fn read_reply(&self, timeout: Duration) -> Result<Value, String> {
        let reply = match self.lines.recv_timeout(timeout) {
            Ok(reply) => reply,
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!(
                    "`serve` did not answer within {} s",
                    timeout.as_secs()
                ));
            }
            Err(RecvTimeoutError::Disconnected) => return Err("`serve` closed its output".into()),
        };
        serde_json::from_str(&reply).map_err(|e| format!("reply is not JSON ({e}): {reply}"))
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        // Closing stdin asks the binary to stop; the kill makes sure.
        self.stdin = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// True when `reply` is a refusal of contract section 7.2: `ok` is false and
/// `refusal` holds a non-empty `code`, `message` and `next`, and an audience.
/// A test stand-in for the harness judge subagent (contract section 5, "The judge through the
/// harness"). It answers each `judge-dispatch` refusal from a queue, the way a stub gateway
/// answers each paid judge call.
///
/// - A signal packet takes the next queued answer, a `{"verdicts": [...]}` object. The reply keeps
///   only the verdicts for the packet's signals. An empty queue, or a `None` entry, sends no
///   reply, so ADLC spends the try and adds the signals.
/// - A measurement judgment packet (a practice's per-target judgment) takes the next queued reply
///   of `push_target_reply`, as text. An empty queue, or a `None` entry, sends no reply.
/// - A relation packet gets `{"relation": <relation>}`, `unclear` unless set.
/// - A decision packet (a blocker report or a long chat) takes the next queued reply of
///   `push_decision_reply`, as text. An empty queue, or a `None` entry, sends no reply.
#[derive(Default)]
pub struct HarnessJudge {
    answers: std::collections::VecDeque<Option<Value>>,
    target_replies: std::collections::VecDeque<Option<String>>,
    decision_replies: std::collections::VecDeque<Option<String>>,
    /// The relation reply for a retroactive run.
    pub relation: Option<String>,
    /// The text of each packet that ADLC dispatched, in order.
    pub packets: Vec<String>,
    /// Each `judge-dispatch` refusal, in order.
    pub refusals: Vec<Value>,
}

impl HarnessJudge {
    /// A judge that answers the next signal packets with these verdict objects, in order.
    pub fn answering(answers: impl IntoIterator<Item = Value>) -> Self {
        Self {
            answers: answers.into_iter().map(Some).collect(),
            ..Self::default()
        }
    }

    /// Queue the reply text for the next measurement judgment packet. `None` sends no reply.
    pub fn push_target_reply(&mut self, reply: Option<String>) {
        self.target_replies.push_back(reply);
    }

    /// Queue the reply text for the next decision packet. `None` sends no reply.
    pub fn push_decision_reply(&mut self, reply: Option<String>) {
        self.decision_replies.push_back(reply);
    }

    /// The number of decision packets that ADLC dispatched.
    pub fn decision_packets(&self) -> usize {
        self.packets
            .iter()
            .filter(|packet| is_decision_packet(packet))
            .count()
    }

    /// Queue one more answer. `None` sends no reply for that packet.
    pub fn push(&mut self, answer: Option<Value>) {
        self.answers.push_back(answer);
    }

    /// The number of signal packets that ADLC dispatched.
    pub fn signal_packets(&self) -> usize {
        self.packets
            .iter()
            .filter(|packet| {
                !is_relation_packet(packet)
                    && !is_target_packet(packet)
                    && !is_decision_packet(packet)
            })
            .count()
    }

    /// The number of measurement judgment packets that ADLC dispatched.
    pub fn target_packets(&self) -> usize {
        self.packets
            .iter()
            .filter(|packet| is_target_packet(packet))
            .count()
    }

    /// Ask `serve` for `request`, and answer each `judge-dispatch` refusal by repeating the call
    /// with `judgeReplies`. A `start` request reports the `judgeDispatch` capability.
    pub fn ask(&mut self, serve: &mut Serve, request: Value, timeout: Duration) -> Value {
        self.ask_with(
            |request| {
                serve
                    .ask(&request.to_string(), timeout)
                    .unwrap_or_else(|e| panic!("{e}"))
            },
            request,
        )
    }

    /// [`HarnessJudge::ask`] over another request channel, such as an in-process engine.
    pub fn ask_with(&mut self, mut ask: impl FnMut(&Value) -> Value, mut request: Value) -> Value {
        if request["op"] == "start" {
            if !request["capabilities"].is_object() {
                request["capabilities"] = serde_json::json!({});
            }
            request["capabilities"]["judgeDispatch"] = Value::Bool(true);
        }
        for _ in 0..8 {
            let reply = ask(&request);
            if reply["refusal"]["code"] != "judge-dispatch" {
                return reply;
            }
            let brief = reply["refusal"]["dispatch"]["brief"].as_str().unwrap_or("");
            let path = brief
                .split_once("Read the file ")
                .and_then(|(_, rest)| rest.split_once(" and follow it."))
                .map(|(path, _)| PathBuf::from(path))
                .unwrap_or_else(|| panic!("the judge brief names no packet file: {reply}"));
            let id = path.file_stem().unwrap().to_string_lossy().into_owned();
            let packet = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read the judge packet {}: {e}", path.display()));
            let answer = if is_target_packet(&packet) {
                self.target_replies.pop_front().flatten()
            } else if is_decision_packet(&packet) {
                self.decision_replies.pop_front().flatten()
            } else if is_relation_packet(&packet) {
                let relation = self.relation.as_deref().unwrap_or("unclear");
                Some(serde_json::json!({"relation": relation}).to_string())
            } else {
                self.answers
                    .pop_front()
                    .flatten()
                    .map(|answer| verdicts_for(&packet, &answer).to_string())
            };
            self.packets.push(packet);
            self.refusals.push(reply);
            if !request["judgeReplies"].is_object() {
                request["judgeReplies"] = serde_json::json!({});
            }
            if let Some(answer) = answer {
                request["judgeReplies"][&id] = Value::String(answer);
            }
        }
        panic!("ADLC kept refusing judge-dispatch: {request}");
    }
}

/// A signal judge answer that adds `behavior-change` and leaves out `unclear-request`.
pub fn behavior_change_verdict() -> Value {
    serde_json::json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"Synthetic behavior change"},
        {"signal":"unclear-request","verdict":"none","reason":"Synthetic request is clear"}
    ]})
}

/// The packet id of a `judge-dispatch` refusal: the file stem of the packet that its brief
/// names.
fn judge_packet_id(reply: &Value) -> Option<String> {
    if reply["refusal"]["code"] != "judge-dispatch" {
        return None;
    }
    let brief = reply["refusal"]["dispatch"]["brief"].as_str()?;
    let (_, rest) = brief.split_once("Read the file ")?;
    let (path, _) = rest.split_once(" and follow it.")?;
    Some(Path::new(path).file_stem()?.to_string_lossy().into_owned())
}

fn is_decision_packet(packet: &str) -> bool {
    packet.starts_with("You sort a blocker report") || packet.starts_with("You choose where")
}

fn is_target_packet(packet: &str) -> bool {
    packet.starts_with("You help decide which changed files")
}

fn is_relation_packet(packet: &str) -> bool {
    !packet.starts_with("You are the signal judge.") && !is_target_packet(packet)
}

/// The verdicts of `answer` for the signals that `packet` asks about.
fn verdicts_for(packet: &str, answer: &Value) -> Value {
    let asked: Vec<String> = packet
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .and_then(|data| {
            data["undecided"].as_array().map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["signal"].as_str().map(str::to_string))
                    .collect()
            })
        })
        .unwrap_or_default();
    let verdicts: Vec<Value> = answer["verdicts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|verdict| {
            verdict["signal"]
                .as_str()
                .is_some_and(|signal| asked.iter().any(|a| a == signal))
        })
        .cloned()
        .collect();
    serde_json::json!({ "verdicts": verdicts })
}

pub fn is_refusal(reply: &Value) -> bool {
    reply["ok"] == Value::Bool(false)
        && matches!(
            reply["refusal"]["audience"].as_str(),
            Some("agent" | "owner")
        )
        && ["code", "message", "next"].iter().all(|k| {
            reply["refusal"][k]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
        })
}

/// True when `value` is a string with more than white space.
pub fn non_empty_str(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

fn git_init(dir: &Path) {
    let status = Command::new("git")
        .args(["init", "--quiet", "--initial-branch=master"])
        .current_dir(dir)
        .status()
        .expect("git is needed for the serve checks");
    assert!(status.success(), "git init failed in {}", dir.display());
}

pub fn run_serve_vectors(bin: &Path, scratch_base: &Path) {
    run_serve_vectors_matching(bin, scratch_base, None);
}

pub fn run_serve_vector(bin: &Path, scratch_base: &Path, id: &str) {
    run_serve_vectors_matching(bin, scratch_base, Some(id));
}

fn run_serve_vectors_matching(bin: &Path, scratch_base: &Path, id: Option<&str>) {
    use crate::{fixture::Scratch, vectors};
    const REPLY: Duration = Duration::from_secs(10);
    let mut errors = Vec::new();
    let cases = vectors::load("adapter/serve.jsonl").unwrap();
    if let Some(id) = id {
        assert!(
            cases.iter().any(|case| case.id() == id),
            "unknown serve vector: {id}"
        );
    }
    for case in cases
        .iter()
        .filter(|case| id.is_none_or(|id| case.id() == id))
    {
        let scratch = Scratch::new(scratch_base, "serve").expect("cannot make a scratch folder");
        git_init(&scratch.path);
        let mut serve = if case.value["providerFixture"] == true {
            // Enable the model path without making an HTTP request.
            Serve::start_with_env(
                bin,
                &scratch.path,
                &[
                    ("AI_GATEWAY_API_KEY", &["synthetic", "key"].join("-")),
                    ("ADLC_AI_GATEWAY_URL", "https://127.0.0.1/v1"),
                    ("ADLC_CURL", scratch.path.join("no-curl").to_str().unwrap()),
                ],
            )
        } else if case.value["openChamber"] == true {
            Serve::start_with_env(bin, &scratch.path, &[("OPENCHAMBER_RUNTIME", "1")])
        } else {
            Serve::start(bin, &scratch.path)
        }
        .unwrap_or_else(|e| panic!("{e}"));
        // Values that an earlier reply gave, by name. A later line names one as `${name}`.
        let mut captured: Vec<(String, String)> = Vec::new();
        for (index, step) in case
            .get("exchange")
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let mut text = step.to_string();
            for (name, value) in &captured {
                text = text.replace(&format!("${{{name}}}"), value);
            }
            let step: Value = serde_json::from_str(&text).expect("a captured value keeps the JSON");
            let step = &step;
            let line = match (step.get("send"), step.get("raw")) {
                (Some(send), _) => send.to_string(),
                (None, Some(raw)) => raw.as_str().unwrap_or("").to_string(),
                (None, None) => unreachable!("checked by the schema"),
            };
            let reply = match serve
                .ask(&line, REPLY)
                .and_then(|first| {
                    let Some(text) = step["judgeReply"].as_str() else {
                        return Ok(first);
                    };
                    // The first dispatch gets `judgeReply`. A later one, such as the signal
                    // judge, gets empty text: the judge gave no answer.
                    let mut send = step["send"].clone();
                    send["judgeReplies"] = serde_json::json!({});
                    let mut reply = first;
                    for index in 0..8 {
                        let Some(id) = judge_packet_id(&reply) else {
                            if index == 0 {
                                return Err(format!("expected a judge dispatch, got {reply}"));
                            }
                            return Ok(reply);
                        };
                        let answer = if index == 0 { text } else { "" };
                        send["judgeReplies"][id] = Value::String(answer.to_owned());
                        reply = serve.ask(&send.to_string(), REPLY)?;
                    }
                    Err(format!("ADLC kept refusing judge-dispatch: {reply}"))
                })
                .and_then(|first| {
                    let Some(ms) = step["expect"]["replyTimeoutMs"].as_u64() else {
                        return Ok(first);
                    };
                    let mut expected =
                        serde_json::json!({"id":step["send"]["id"], "replyTimeoutMs":ms});
                    if let Some(stage) = step["expect"]["replyStage"].as_str() {
                        expected["stage"] = stage.into();
                    }
                    if first != expected {
                        return Err(format!("expected budget {expected}, got {first}"));
                    }
                    serve.read_reply(REPLY)
                }) {
                Ok(reply) => reply,
                Err(e) => {
                    errors.push(format!("{} step {index}: {e}", case.at()));
                    break;
                }
            };
            if let Some(problem) = check_serve_reply(step, &reply) {
                errors.push(format!(
                    "{} step {index}: {problem}. Reply: {reply}",
                    case.at()
                ));
            }
            for (name, pointer) in step["expect"]["capture"].as_object().into_iter().flatten() {
                match reply
                    .pointer(pointer.as_str().unwrap_or(""))
                    .and_then(Value::as_str)
                {
                    Some(value) => captured.push((name.clone(), value.to_string())),
                    None => errors.push(format!(
                        "{} step {index}: no text at {pointer} to capture. Reply: {reply}",
                        case.at()
                    )),
                }
            }
        }
    }
    assert!(
        errors.is_empty(),
        "{} problems in {} vectors:\n{}",
        errors.len(),
        cases.len(),
        errors.join("\n")
    );
}

fn check_serve_reply(step: &Value, reply: &Value) -> Option<String> {
    let expect = &step["expect"];
    if reply.get("replyTimeoutMs").is_some() {
        return Some("unexpected reply budget line".into());
    }
    if expect["idNull"] == Value::Bool(true) {
        if !reply["id"].is_null() {
            return Some("the reply's id should be null".into());
        }
    } else if reply["id"] != step["send"]["id"] {
        return Some(format!("the reply's id should be {}", step["send"]["id"]));
    }
    if reply["ok"] != expect["ok"] {
        return Some(format!("ok should be {}", expect["ok"]));
    }
    if let Some(decision) = expect["decision"].as_str()
        && reply["decision"].as_str() != Some(decision)
    {
        return Some(format!("decision should be {decision:?}"));
    }
    if expect.get("nudge").is_some() && !reply["nudge"].is_null() {
        return Some("there should be no nudge".into());
    }
    if let Some(title) = expect.get("sessionTitle") {
        let expected = (!title.is_null()).then_some(title);
        if reply.get("sessionTitle") != expected {
            return Some(format!(
                "sessionTitle should be {title:?} (null means absent)"
            ));
        }
    }
    if let Some(needles) = expect["nudgeIncludes"].as_array() {
        let Some(nudge) = reply["nudge"].as_str() else {
            return Some("nudge should be a string".into());
        };
        for needle in needles {
            let needle = needle.as_str().unwrap();
            if !nudge.contains(needle) {
                return Some(format!("nudge should include {needle:?}"));
            }
        }
    }
    if expect["textNonEmpty"] == Value::Bool(true) && !non_empty_str(&reply["text"]) {
        return Some("text should be a non-empty string".into());
    }
    for needle in expect["textIncludes"].as_array().into_iter().flatten() {
        let needle = needle.as_str().unwrap();
        if !reply["text"].as_str().unwrap_or("").contains(needle) {
            return Some(format!("text should include {needle:?}"));
        }
    }
    for pointer in expect["present"].as_array().into_iter().flatten() {
        let pointer = pointer.as_str().unwrap();
        if reply.pointer(pointer).is_none_or(Value::is_null) {
            return Some(format!("the reply should have a value at {pointer:?}"));
        }
    }
    if let Some(code) = expect["code"].as_str()
        && reply["refusal"]["code"].as_str() != Some(code)
    {
        return Some(format!("refusal.code should be {code:?}"));
    }
    for field in expect["absent"].as_array().into_iter().flatten() {
        let field = field.as_str().unwrap();
        if reply.get(field).is_some() {
            return Some(format!("the reply should have no {field:?}"));
        }
    }
    if expect["refusal"] == Value::Bool(true) && !is_refusal(reply) {
        return Some(
            "a refusal needs ok false and a non-empty refusal.code, .message and .next".into(),
        );
    }
    for needle in expect["nextIncludes"].as_array().into_iter().flatten() {
        let needle = needle.as_str().unwrap();
        if !reply["refusal"]["next"]
            .as_str()
            .unwrap_or("")
            .contains(needle)
        {
            return Some(format!("refusal.next should include {needle:?}"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_only_cargo_test() {
        let here = Path::new(".");
        for bad in ["", "sh -c true", "cargo build", "rm -rf x"] {
            let err = run_test_command(bad, here, here).err().unwrap_or_default();
            assert!(err.contains("not `cargo test"), "{bad:?}: {err}");
        }
    }
}
