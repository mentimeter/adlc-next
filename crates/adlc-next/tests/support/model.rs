//! A scripted stand-in for the model. It does what an agent does: writes
//! files and calls the verbs of `adlc-next serve`, in the order a script says.
//! A turn is a list of calls replayed in the order given, so a test can send
//! `done` before the file it needs exists, as a harness may.

use super::{BIN, scratch_repo};
use adlc_conformance::core::Serve;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const REPLY: Duration = Duration::from_secs(30);

/// One thing the stand-in does.
pub enum Call {
    /// Write `text` to `path`, relative to the repository.
    Write { path: String, text: String },
    /// Send a request. `id` and `session` are filled in when missing.
    Send(Value),
    /// Kill the process, as a crash or a closed terminal would.
    Kill,
    /// Start a new process and use `session` from now on.
    Restart { session: String },
}

impl Call {
    pub fn write(path: impl Into<String>, text: impl Into<String>) -> Call {
        Call::Write {
            path: path.into(),
            text: text.into(),
        }
    }

    pub fn send(op: &str) -> Call {
        Call::Send(json!({ "op": op }))
    }

    pub fn send_with(op: &str, fields: Value) -> Call {
        let mut request = fields;
        request["op"] = json!(op);
        Call::Send(request)
    }
}

pub struct Model {
    pub repo: PathBuf,
    session: String,
    serve: Option<Serve>,
    sent: u32,
    table: &'static str,
    personal_settings: bool,
    env: Vec<(&'static str, String)>,
    /// The program that serves, when not the built binary: a copy that a core install may replace.
    bin: Option<PathBuf>,
    nonces: Vec<Value>,
    // Keep the guard last so the process stops before its folder is removed.
    _scratch: adlc_conformance::fixture::Scratch,
}

impl Model {
    /// A new model in a new repository, with session `s-1`.
    pub fn new(label: &str) -> Model {
        Self::with_table(label, "stubs")
    }

    pub fn builtin(label: &str) -> Model {
        // These scenarios check the planning lifecycle, not signal classification.
        Self::with_table(label, "planning")
    }

    /// A planning model whose owner set the question level `close-calls`. Planner questions
    /// wait for the owner at `questions`, before the plan approval.
    #[allow(dead_code)]
    pub fn asking_first(label: &str) -> Model {
        let model = Self::builtin(label);
        let settings = model.repo.join(".git/personal/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        // These runs go on to the builder at `test-first`, so test-first is on.
        std::fs::write(
            &settings,
            super::planning::asking_first(json!({"testFirst":{"mode":"on"}})),
        )
        .unwrap();
        model.with_personal_settings()
    }

    pub fn signal_driven(label: &str) -> Model {
        Self::with_table(label, "builtin")
    }

    fn with_table(label: &str, table: &'static str) -> Model {
        let repo = scratch_repo(label);
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            if table == "planning" {
                r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},"testFirst":{"mode":"on"}}"#
            } else {
                r#"{"signing":{"mode":"unsigned"},"testFirst":{"mode":"on"}}"#
            },
        )
        .unwrap();
        // Person approval statements bind to a real, synthetic commit.
        for args in [
            vec!["config", "user.name", "Synthetic"],
            vec!["config", "user.email", "a@example.org"],
            vec!["commit", "--allow-empty", "--no-gpg-sign", "-m", "base"],
        ] {
            let output = adlc_conformance::test_env::git()
                .current_dir(&repo)
                .env("HOME", &repo)
                .env("USERPROFILE", &repo)
                .env("GNUPGHOME", repo.join("no-keyring"))
                .env("GIT_CONFIG_GLOBAL", repo.join("no-global"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let mut model = Model {
            repo: repo.path.clone(),
            session: "s-1".into(),
            serve: None,
            sent: 0,
            table,
            personal_settings: false,
            env: vec![],
            bin: None,
            nonces: vec![],
            _scratch: repo,
        };
        model.start_process();
        model
    }

    fn start_process(&mut self) {
        let settings = self.repo.join(".git/personal/settings.json");
        // A title budget that no reply reaches: a busy machine cannot turn a title into a late one.
        let mut env = vec![
            ("ADLC_NEXT_STEP_TABLE", self.table),
            ("ADLC_NEXT_TEST_LIMITS", "session-title=600000"),
        ];
        if self.personal_settings {
            env.push(("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()));
        }
        env.extend(self.env.iter().map(|(key, value)| (*key, value.as_str())));
        let bin = self.bin.as_deref().unwrap_or(Path::new(BIN));
        let serve = Serve::start_with_env(bin, &self.repo, &env).unwrap_or_else(|e| panic!("{e}"));
        self.serve = Some(serve);
    }

    /// A model whose owner set `session.titleRule` to `rule`, from the start.
    #[allow(dead_code)]
    pub fn with_title_rule(self, rule: &str) -> Self {
        let settings = self.repo.join(".git/personal/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(
            &settings,
            json!({"session": {"titleRule": rule}}).to_string(),
        )
        .unwrap();
        self.with_personal_settings()
    }

    pub fn with_personal_settings(mut self) -> Self {
        self.serve = None;
        self.personal_settings = true;
        self.start_process();
        self
    }

    /// Serve from `bin` with `env`, from now on.
    #[allow(dead_code)]
    pub fn with_binary(mut self, bin: PathBuf, env: Vec<(&'static str, String)>) -> Self {
        self.serve = None;
        self.bin = Some(bin);
        self.env = env;
        self.start_process();
        self
    }

    pub fn with_env(mut self, env: Vec<(&'static str, String)>) -> Self {
        self.serve = None;
        self.env = env;
        self.start_process();
        self
    }

    /// Replays one turn and returns the reply to each `Send`, in order.
    pub fn replay(&mut self, turn: Vec<Call>) -> Vec<Value> {
        let mut replies = Vec::new();
        for call in turn {
            match call {
                Call::Write { path, text } => {
                    let target = self.repo.join(path);
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent).expect("cannot make a folder");
                    }
                    std::fs::write(&target, text).expect("cannot write a file");
                }
                Call::Send(mut request) => {
                    self.sent += 1;
                    if request.get("id").is_none() {
                        request["id"] = json!(format!("r-{}", self.sent));
                    }
                    if request.get("session").is_none() {
                        request["session"] = json!(self.session);
                    }
                    let serve = self.serve.as_mut().expect("the process was killed");
                    let reply = timed_ask(serve, &request);
                    assert_eq!(reply["id"], request["id"], "the id must come back");
                    if reply["forward"].is_string() {
                        self.nonces.push(reply["forward"].clone());
                        if self.nonces.len() > 64 {
                            self.nonces.remove(0);
                        }
                    }
                    replies.push(reply);
                }
                Call::Kill => self.serve = None,
                Call::Restart { session } => {
                    self.serve = None;
                    self.session = session;
                    self.start_process();
                }
            }
        }
        replies
    }

    /// Replays a turn that sends one request, and returns its reply.
    /// Runs one Claude Code hook of ADLC in this repository, as `hook.mjs` would,
    /// with `input` on stdin. Returns what the hook prints.
    #[allow(dead_code)]
    pub fn hook(&self, event: &str, input: &Value) -> String {
        use std::io::Write;
        let settings = self.repo.join(".git/personal/settings.json");
        let mut command =
            adlc_conformance::core::isolated_command(self.bin.as_deref().unwrap_or(Path::new(BIN)));
        command
            .args(["hook", event])
            .current_dir(&self.repo)
            .env("CLAUDE_PROJECT_DIR", &self.repo)
            .env("ADLC_NEXT_STEP_TABLE", self.table)
            .envs(self.env.iter().map(|(key, value)| (*key, value.as_str())))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if self.personal_settings {
            command.env("ADLC_NEXT_SETTINGS", &settings);
        }
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    pub fn one(&mut self, call: Call) -> Value {
        let mut replies = self.replay(vec![call]);
        assert_eq!(replies.len(), 1, "expected one reply");
        replies.remove(0)
    }

    pub fn nonces(&self) -> &[Value] {
        &self.nonces
    }

    /// The lines of the run's `log.jsonl`, parsed.
    pub fn log(&self, run: &str) -> Vec<Value> {
        let common = git(&self.repo, &["rev-parse", "--git-common-dir"]);
        let path = self
            .repo
            .join(common)
            .join("adlc-next")
            .join("runs")
            .join(run)
            .join("log.jsonl");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        text.lines()
            .map(|l| serde_json::from_str(l).expect("a log line is JSON"))
            .collect()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git is needed for these tests");
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The path of the note that a builtin stub step wants.
pub fn note_path(run: &str, step: &str) -> String {
    let run_folder = adlc_evidence::run_folder::name(run, None);
    format!(".adlc/changes/{run_folder}/{step}.md")
}

/// Asserts `reply` is a root step packet with exactly the fields of contract 7.2.
pub fn assert_packet(reply: &Value, step: &str, position: [u64; 2]) {
    assert_packet_shape(reply, step, position, true);
}

/// Asserts the same fields, with no title for a session that did not start the run.
pub fn assert_untitled_packet(reply: &Value, step: &str, position: [u64; 2]) {
    assert_packet_shape(reply, step, position, false);
}

fn assert_packet_shape(reply: &Value, step: &str, position: [u64; 2], titled: bool) {
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], step, "{reply}");
    assert_eq!(reply["position"], json!(position), "{reply}");
    let mut keys: Vec<&str> = reply
        .as_object()
        .expect("a reply is an object")
        .keys()
        .map(String::as_str)
        .filter(|k| *k != "id" && *k != "ok")
        .collect();
    keys.sort_unstable();
    let mut want = vec![
        "dispatch",
        "folder",
        "handle",
        "instruction",
        "mayWrite",
        "stepPhase",
        "position",
        "questions",
        "run",
        "step",
        "waitingFor",
    ];
    // A packet that waits on the owner ends with ADLC's one-line next step,
    // and carries its structured ask block when an owner question is open.
    if reply["waitingFor"] == "owner" {
        want.push("nextStep");
        assert!(
            reply["nextStep"]
                .as_str()
                .is_some_and(|line| line.starts_with("Next step") && !line.contains('\n')),
            "{reply}"
        );
        if reply["dispatch"].is_null()
            && reply["questions"]
                .as_array()
                .is_some_and(|questions| !questions.is_empty())
        {
            want.push("ask");
            assert!(
                reply["ask"].is_object() && reply["ask"]["options"].is_array(),
                "{reply}"
            );
        }
    }
    // A packet at the first step of a new phase explains that phase in one fixed line.
    if let Some(intro) = reply.get("phaseIntro") {
        want.push("phaseIntro");
        let label = reply["stepPhase"]["label"].as_str().unwrap_or_default();
        assert!(
            intro.as_str().is_some_and(
                |line| line.starts_with(&format!("**{label}")) && !line.contains('\n')
            ),
            "{reply}"
        );
    }
    // The default session title names the phase key of the packet's phase, such as P1.
    if let Some(key) = reply["stepPhase"]["label"]
        .as_str()
        .and_then(|label| label.split_whitespace().next())
        && titled
    {
        assert!(
            reply["sessionTitle"]
                .as_str()
                .is_some_and(|title| title.contains(key)),
            "{reply}"
        );
    }
    if titled {
        want.push("sessionTitle");
        assert!(
            reply["sessionTitle"]
                .as_str()
                .is_some_and(|title| { !title.trim().is_empty() && title.chars().count() <= 80 }),
            "{reply}"
        );
    }
    want.sort_unstable();
    assert_eq!(keys, want, "a packet has exactly the 7.2 fields: {reply}");
    assert!(
        reply["instruction"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
    );
    assert!(reply["mayWrite"].is_array());
}

/// Asserts `reply` is a refusal with `code` and a next action.
pub fn assert_refusal(reply: &Value, code: &str) {
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], code, "{reply}");
    for key in ["message", "next"] {
        assert!(
            reply["refusal"][key]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            "refusal.{key} must not be empty: {reply}"
        );
    }
}

/// Sends `request` and returns the reply. It writes the time of each request to stderr,
/// which the test runner shows when a test fails, so a slow run shows which request
/// used the time. The line names the step of the reply; the line before a timeout
/// names the step that the request was in. A request without a reply within `REPLY`
/// fails the test.
fn timed_ask(serve: &mut Serve, request: &Value) -> Value {
    let started = std::time::Instant::now();
    let reply = serve.ask(&request.to_string(), REPLY);
    let name = format!("{} op={}", request["id"], request["op"]);
    let ms = started.elapsed().as_millis();
    match reply {
        Ok(reply) => {
            eprintln!(
                "serve request {name}: {ms} ms, reply step={}",
                reply["step"]
            );
            reply
        }
        Err(e) => {
            eprintln!("serve request {name}: {ms} ms, no reply");
            panic!("{e} (request {name})")
        }
    }
}
