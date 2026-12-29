//! Remote decisions: the owner approves, stops or archives a run, answers a handover, or
//! installs a release core on the run's machine, from another clone (contract §7.1, "Act on a
//! run from another machine", and §7.2, "Remote decisions").
//!
//! Origin is `ssh://git@github.com/acme/app.git`, so the run binds to `acme/app`. A
//! synthetic `ssh` program serves it from a local bare repository. The owner's command
//! runs in a pseudo-terminal from `script`. Keys are made at run time; none is committed.
use crate::support;
use adlc_paths::quote::shell_quote;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use support::model::{Call, Model};

const SPEC: &str = include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md");
const TICKET: &str = include_str!("../../../adlc-ticket/tests/fixtures/tickets/good/basic.json");
const ORIGIN: &str = "ssh://git@github.com/acme/app.git";
const OTHER_RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YZ";

/// Every git call ignores the machine's global and system config, so no URL rewrite
/// of the test machine reaches the synthetic origin.
fn isolated(command: &mut std::process::Command) -> &mut std::process::Command {
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_COUNT", "0")
}

fn run_git(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> String {
    let output = isolated(&mut adlc_conformance::test_env::git())
        .current_dir(dir)
        .envs(env.iter().copied())
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn run_git_input(dir: &Path, args: &[&str], input: &[u8]) -> String {
    use std::io::Write;
    let mut child = isolated(&mut adlc_conformance::test_env::git())
        .current_dir(dir)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Keys, origin and the synthetic ssh program, outside every repository.
struct World {
    dir: adlc_conformance::fixture::Scratch,
    owner_key: PathBuf,
    agent_key: PathBuf,
    owner_public: String,
    bare: PathBuf,
    ssh: String,
    /// The `signing` settings of the base config.
    signing: Value,
}

impl World {
    /// `None` without ssh-keygen or script outside CI.
    fn new(label: &str) -> Option<Self> {
        Self::create(label, true)
    }

    /// Like [`World::new`], for tests whose owner signs on ADLC's page, not in a terminal:
    /// they need no `script`.
    fn for_pages(label: &str) -> Option<Self> {
        Self::create(label, false)
    }

    fn create(label: &str, terminal: bool) -> Option<Self> {
        let dir = adlc_conformance::target_scratch!(&format!("{label}-world"));
        let key = |name: &str| -> Option<(PathBuf, String)> {
            let key = dir.path.join(name);
            let made = adlc_conformance::test_env::ssh_keygen(
                "the remote decision tests",
                std::process::Command::new("ssh-keygen")
                    .args(["-q", "-t", "ed25519", "-N", "", "-C", "synthetic", "-f"])
                    .arg(&key),
            )?;
            assert!(made.status.success(), "{made:?}");
            let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
            Some((key, public.trim().to_string()))
        };
        if terminal && adlc_conformance::test_env::skip_without_script("the remote decision tests")
        {
            return None;
        }
        let (owner_key, owner_public) = key("owner")?;
        let (agent_key, _) = key("agent")?;
        let bare = dir.path.join("origin.git");
        run_git(
            &dir.path,
            &[],
            &[
                "init",
                "-q",
                "--bare",
                "--initial-branch=master",
                "origin.git",
            ],
        );
        let ssh = dir.path.join("ssh");
        let bare_shown = bare.display().to_string().replace('\\', "/");
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\nfor last; do :; done\ncase \"$last\" in\n  git-upload-pack*) exec git-upload-pack '{0}' ;;\n  git-receive-pack*) exec git-receive-pack '{0}' ;;\nesac\nexit 1\n",
                bare_shown
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let ssh = ssh.display().to_string().replace('\\', "/");
        Some(Self {
            dir,
            owner_key,
            agent_key,
            owner_public,
            bare,
            ssh,
            signing: json!({"mode":"unsigned"}),
        })
    }

    fn env(&self) -> [(&str, &str); 1] {
        [("GIT_SSH_COMMAND", self.ssh.as_str())]
    }

    /// A run on branch `feature` at its first step, with origin and the owner's key in
    /// the base's grantKeys. `gates` overrides human gates of the base.
    fn started(&self, label: &str, gates: Value) -> (Model, String) {
        self.started_on(Model::builtin(label), gates)
    }

    /// [`World::started`] on `model`.
    fn started_on(&self, model: Model, gates: Value) -> (Model, String) {
        let (model, run, _) = self.started_reply_on(model, gates);
        (model, run)
    }

    /// [`World::started_on`], with the start reply.
    fn started_reply_on(&self, model: Model, gates: Value) -> (Model, String, Value) {
        self.started_reply_with(model, gates, vec![])
    }

    /// [`World::started_reply_on`], where ADLC also has each variable of `extra`.
    fn started_reply_with(
        &self,
        model: Model,
        gates: Value,
        extra: Vec<(&'static str, String)>,
    ) -> (Model, String, Value) {
        let mut env = vec![
            ("GIT_SSH_COMMAND", self.ssh.clone()),
            ("GIT_CONFIG_GLOBAL", "/dev/null".into()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_COUNT", "0".into()),
        ];
        env.extend(extra);
        let mut model = model.with_env(env);
        let repo = model.repo.clone();
        let env = self.env();
        run_git(&repo, &[], &["remote", "add", "origin", ORIGIN]);
        let config = json!({"signing":self.signing,"test":{"command":"git status --short"},
            "humanGates":{"level":"standard","gates":gates,"grantKeys":[self.owner_public]}});
        std::fs::write(repo.join(".adlc/config.json"), config.to_string()).unwrap();
        run_git(&repo, &[], &["add", "--", ".adlc/config.json"]);
        run_git(
            &repo,
            &[],
            &["commit", "-q", "--no-gpg-sign", "-m", "Policy"],
        );
        run_git(&repo, &env, &["push", "-q", "origin", "master"]);
        run_git(&repo, &env, &["fetch", "-q", "origin"]);
        run_git(&repo, &[], &["remote", "set-head", "origin", "master"]);
        run_git(&repo, &[], &["checkout", "-q", "-b", "feature"]);
        let reply = model.one(Call::send_with(
            "start",
            json!({"request":"Export rows as text"}),
        ));
        assert_eq!(reply["ok"], true, "{reply}");
        let run = reply["run"].as_str().unwrap().to_owned();
        (model, run, reply)
    }

    /// A run at `plan` whose agent ended its turn after every reminder, so ADLC
    /// opened the owner question `handover-plan`.
    fn run_at_handover(&self, label: &str) -> (Model, String) {
        // The person, not the policy, answers handovers.
        let (mut model, run) = self.started(label, json!({"handover":"person"}));
        open_handover(&mut model);
        (model, run)
    }

    /// A run on branch `feature` that waits for the owner's plan approval.
    fn run_at_approval(&self, label: &str) -> (Model, String) {
        self.run_at_approval_on(Model::builtin(label))
    }

    /// [`World::run_at_approval`] on `model`.
    fn run_at_approval_on(&self, model: Model) -> (Model, String) {
        let (mut model, run) = self.started_on(model, json!({}));
        let run_folder = adlc_evidence::run_folder::name(&run, None);
        let repo = model.repo.clone();
        let mut ticket: Value = serde_json::from_str(TICKET).unwrap();
        ticket["id"] = json!(run);
        ticket["decisions"] = json!([]);
        ticket["signals"] = json!([
            {"id":"unclear-request","from":"request","reason":"Synthetic signal"},
            {"id":"sensitive-code","from":"request","reason":"Synthetic signal"}
        ]);
        model.replay(vec![
            Call::write(format!(".adlc/changes/{run_folder}/ticket.json"), ticket.to_string()),
            Call::write(format!(".adlc/changes/{run_folder}/spec.md"), SPEC),
            Call::write(
                format!(".adlc/changes/{run_folder}/questions.json"),
                r#"[{"id":"D1","text":"Which format?","options":[],"recommended":"CSV","reason":"Keeps rows portable."}]"#,
            ),
        ]);
        model.one(Call::send("done"));
        ticket["decisions"] = json!([{"id":"D1","question":"Which format?","answer":"CSV","by":"policy","noChange":true}]);
        let path = repo.join(format!(".adlc/changes/{run_folder}/ticket.json"));
        let mut current: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        current["decisions"][0]["noChange"] = json!(true);
        model.replay(vec![Call::write(
            format!(".adlc/changes/{run_folder}/ticket.json"),
            current.to_string(),
        )]);
        let reply = model.one(Call::send("done"));
        assert_eq!(reply["step"], "plan-approval", "{reply}");
        assert_eq!(reply["waitingFor"], "owner", "{reply}");
        (model, run)
    }

    /// The owner's own clone of origin.
    fn owner_clone(&self, label: &str) -> PathBuf {
        let clone = self.dir.path.join(format!("owner-{label}"));
        run_git(
            &self.dir.path,
            &[],
            &[
                "clone",
                "-q",
                self.bare.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        run_git(&clone, &[], &["remote", "set-url", "origin", ORIGIN]);
        run_git(&clone, &[], &["config", "user.name", "Synthetic Owner"]);
        run_git(&clone, &[], &["config", "user.email", "owner@example.org"]);
        clone
    }

    /// Runs `adlc-next <args>` in the owner's clone, in a pseudo-terminal, and types
    /// `word`. Returns the JSON reply.
    fn owner(&self, clone: &Path, args: &[&str], word: &str) -> Value {
        self.owner_with(clone, args, word, &[])
    }

    /// [`World::owner`] with more environment variables.
    fn owner_with(&self, clone: &Path, args: &[&str], word: &str, env: &[(&str, String)]) -> Value {
        let mut line = shell_quote(support::BIN);
        for arg in args {
            line.push(' ');
            line.push_str(&shell_quote(arg));
        }
        use std::io::Write;
        let mut child = isolated(&mut adlc_conformance::core::clean_command("script"))
            .args(["-q", "-e", "-c", &line, "/dev/null"])
            .current_dir(clone)
            .env("GIT_SSH_COMMAND", &self.ssh)
            .envs(env.iter().map(|(key, value)| (*key, value.as_str())))
            .env_remove("ADLC_NEXT_EVAL")
            .env_remove("ADLC_NEXT_GRANT")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{word}\n").as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).replace('\r', "");
        let start = text
            .rfind("\n{\n")
            .map(|at| at + 1)
            .or_else(|| text.starts_with("{\n").then_some(0))
            .unwrap_or_else(|| panic!("no JSON reply: {text}"));
        let end = text.rfind('}').unwrap();
        serde_json::from_str(&text[start..=end]).unwrap_or_else(|e| panic!("{e}: {text}"))
    }

    /// The environment of ADLC in the owner's clone, where git signs with `key`.
    fn page_env(&self, clone: &Path, key: &Path) -> Vec<(&'static str, String)> {
        run_git(clone, &[], &["config", "gpg.format", "ssh"]);
        run_git(
            clone,
            &[],
            &["config", "user.signingkey", key.to_str().unwrap()],
        );
        vec![
            ("GIT_SSH_COMMAND", self.ssh.clone()),
            ("GIT_CONFIG_GLOBAL", "/dev/null".into()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_COUNT", "0".into()),
            ("ADLC_NEXT_STEP_TABLE", "stubs".into()),
            // No SSH agent of the test machine takes part.
            (
                "SSH_AUTH_SOCK",
                clone.join(".git/no-agent").to_str().unwrap().into(),
            ),
            (
                "ADLC_NEXT_SETTINGS",
                clone
                    .join(".git/personal-settings.json")
                    .to_str()
                    .unwrap()
                    .into(),
            ),
        ]
    }

    /// Sends `request` from the top-level chat `owner` of the owner's clone, where git signs with
    /// `key`. Returns the reply.
    fn owner_request(&self, clone: &Path, key: &Path, mut request: Value) -> Value {
        let env = self.page_env(clone, key);
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let mut serve =
            adlc_conformance::core::Serve::start_with_env(Path::new(support::BIN), clone, &env)
                .unwrap();
        let wait = std::time::Duration::from_secs(60);
        let root = serve
            .ask(
                &json!({"id":"r-1","op":"tool-before","session":"owner","parentSession":null,
                    "tool":"read","args":{"filePath":"README.md"}})
                .to_string(),
                wait,
            )
            .unwrap();
        assert_eq!(root["ok"], true, "{root}");
        request["id"] = json!("r-2");
        request["session"] = json!("owner");
        serve.ask(&request.to_string(), wait).unwrap()
    }

    /// Asks for ADLC's remote-decision page in the owner's clone.
    fn owner_page(&self, clone: &Path, key: &Path, params: &Value) -> Value {
        self.owner_request(
            clone,
            key,
            json!({"op":"confirm","kind":"remote-decision","params":params,
                "reason":"The owner approves from their own clone."}),
        )
    }

    /// Gives the answered page to `adlc-next approve --chat` in the owner's clone.
    fn owner_click(&self, clone: &Path, key: &Path, prompt: &Value, button: &str) -> Value {
        self.owner_click_as(clone, key, "owner", prompt, button)
    }

    /// [`World::owner_click`] from the chat `session`.
    fn owner_click_as(
        &self,
        clone: &Path,
        key: &Path,
        session: &str,
        prompt: &Value,
        button: &str,
    ) -> Value {
        use std::io::Write;
        let env = self.page_env(clone, key);
        let mut child = isolated(&mut adlc_conformance::core::isolated_command(support::BIN))
            .current_dir(clone)
            .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
            .args(["approve", "--chat"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({"session":session,"tool":"openchamber_render","input":prompt["confirmPage"],
            "data":{"button":button},"nonces":[prompt["forward"]]});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
    }

    /// A decision signed with `key` and pushed straight to origin, as an agent with push
    /// rights could do. Returns the decision id.
    fn push_signed(&self, run: &str, key: &Path, decision: &Value, name_time: &str) -> String {
        let bytes = format!("{decision}\n");
        let file = self.dir.path.join("forged.json");
        std::fs::write(&file, &bytes).unwrap();
        let _ = std::fs::remove_file(self.dir.path.join("forged.json.sig"));
        let signed = std::process::Command::new("ssh-keygen")
            .args(["-q", "-Y", "sign", "-n", "adlc-next-remote", "-f"])
            .arg(key)
            .arg(&file)
            .status()
            .unwrap();
        assert!(signed.success());
        let signature = std::fs::read(self.dir.path.join("forged.json.sig")).unwrap();
        let id = adlc_signals::remote::id(bytes.as_bytes());
        self.push_files(
            run,
            &format!("{name_time}-{id}"),
            bytes.as_bytes(),
            &signature,
        );
        id
    }

    fn push_files(&self, run: &str, name: &str, decision: &[u8], signature: &[u8]) {
        self.push_files_to(
            &format!("refs/adlc/remote/{run}/{name}"),
            decision,
            signature,
        );
    }

    /// Writes a decision commit straight to `reference` on origin.
    fn push_files_to(&self, reference: &str, decision: &[u8], signature: &[u8]) {
        let bare = &self.bare;
        let blob_a = run_git_input(bare, &["hash-object", "-w", "--stdin"], decision);
        let blob_b = run_git_input(bare, &["hash-object", "-w", "--stdin"], signature);
        let tree = run_git_input(
            bare,
            &["mktree"],
            format!(
                "100644 blob {blob_a}\tdecision.json\n100644 blob {blob_b}\tdecision.json.sig\n"
            )
            .as_bytes(),
        );
        let commit = run_git(
            bare,
            &[
                ("GIT_AUTHOR_NAME", "Agent"),
                ("GIT_AUTHOR_EMAIL", "agent@example.org"),
                ("GIT_COMMITTER_NAME", "Agent"),
                ("GIT_COMMITTER_EMAIL", "agent@example.org"),
            ],
            &["commit-tree", &tree, "-m", "Remote decision"],
        );
        run_git(bare, &[], &["update-ref", reference, &commit]);
    }
}

/// Ends the agent's turn until ADLC opens `handover-plan`.
fn open_handover(model: &mut Model) {
    for _ in 0..3 {
        let reply = model.one(Call::send("turn-ended"));
        assert!(reply["nudge"].is_string(), "{reply}");
    }
    let reply = model.one(Call::send("turn-ended"));
    assert!(
        reply["nudge"]
            .as_str()
            .is_some_and(|nudge| nudge.contains("handover-plan")),
        "{reply}"
    );
}

/// The generation and the command words for `answer` from the packet's
/// `answerElsewhere`, without the program name.
fn answer_command(packet: &Value, answer: &str) -> (String, Vec<String>) {
    let questions = packet["answerElsewhere"]["questions"]
        .as_array()
        .unwrap_or_else(|| panic!("no answerElsewhere: {packet}"));
    assert_eq!(questions.len(), 1, "{packet}");
    assert_eq!(questions[0]["question"], "handover-plan", "{packet}");
    let generation = questions[0]["generation"].as_str().unwrap().to_owned();
    // The page that signs the same answer, in a chat on the owner's clone.
    let page = &questions[0]["confirm"][answer];
    assert_eq!(page["kind"], "remote-decision", "{packet}");
    assert_eq!(page["params"]["action"], "answer", "{packet}");
    assert_eq!(
        page["params"]["generation"],
        generation.as_str(),
        "{packet}"
    );
    assert_eq!(page["params"]["answer"], answer, "{packet}");
    let command = questions[0]["commands"][answer].as_str().unwrap();
    let words: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
    assert_eq!(words[0], "adlc-next", "{command}");
    (generation, words[1..].to_vec())
}

fn fresh_answer(run: &str, generation: &str, answers: u64, answer: &str, marker: &str) -> Value {
    let mut decision = fresh_stop(run);
    decision["action"] = json!("answer");
    decision["question"] = json!("handover-plan");
    decision["nonce"] = json!(marker);
    let object = decision.as_object_mut().unwrap();
    // The canonical order puts generation and answer before nonce.
    let (marker, issued, expires) = (
        object.remove("nonce").unwrap(),
        object.remove("issued").unwrap(),
        object.remove("expires").unwrap(),
    );
    object.insert("generation".into(), json!(generation));
    object.insert("answers".into(), json!(answers));
    object.insert("answer".into(), json!(answer));
    object.insert("nonce".into(), marker);
    object.insert("issued".into(), issued);
    object.insert("expires".into(), expires);
    decision
}

fn outcomes(reply: &Value) -> Vec<String> {
    reply["remoteDecisions"]
        .as_array()
        .unwrap_or_else(|| panic!("no remoteDecisions: {reply}"))
        .iter()
        .map(|entry| entry["outcome"].as_str().unwrap().to_string())
        .collect()
}

fn approval(repo: &Path, run: &str) -> Option<(String, Value)> {
    adlc_evidence::read_chain(repo, run)
        .unwrap()
        .into_iter()
        .rfind(|(_, bytes)| {
            serde_json::from_slice::<Value>(bytes).unwrap()["predicate"]["step"] == "plan-approval"
        })
        .map(|(commit, bytes)| (commit, serde_json::from_slice(&bytes).unwrap()))
}

fn stop_decision(run: &str) -> Value {
    json!({"schema":"adlc.remote/1","repository":"acme/app","run":run,"action":"stop","question":"stop",
        "nonce":"0123456789abcdef0123456789abcdef","issued":"2026-01-01T00:00:00Z","expires":"2026-01-02T00:00:00Z"})
}

fn fresh_stop(run: &str) -> Value {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut decision = stop_decision(run);
    decision["issued"] = json!(adlc_evidence::timestamp_at(now - 60));
    decision["expires"] = json!(adlc_evidence::timestamp_at(now + 3600));
    decision
}

#[test]
fn a_forged_or_wrong_run_decision_is_refused_and_the_owner_approves_from_another_clone() {
    let Some(world) = World::new("remote-approve") else {
        return;
    };
    let (mut model, run) = world.run_at_approval("remote-approve");
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let packet = model.one(Call::send("next"));
    let elsewhere = &packet["approveElsewhere"];
    assert_eq!(
        elsewhere["approve"],
        format!("adlc-next approve --remote feature --run {run}"),
        "{packet}"
    );
    assert_eq!(elsewhere["branchPushed"], true, "{packet}");
    let plan_commits = |repo: &Path| {
        run_git(repo, &[], &["log", "--format=%s"])
            .lines()
            .filter(|subject| *subject == "chore(plan): update plan files")
            .count()
    };
    assert_eq!(
        plan_commits(&model.repo),
        1,
        "approveElsewhere leaves one plan commit"
    );

    // An agent with push rights signs with a key that the run base does not list.
    let mut forged = fresh_stop(&run);
    forged["nonce"] = json!("11111111111111111111111111111111");
    world.push_signed(&run, &world.agent_key, &forged, "20260101T000001Z");
    // A listed key's decision for another run.
    let mut other = fresh_stop(OTHER_RUN);
    other["nonce"] = json!("22222222222222222222222222222222");
    world.push_signed(&run, &world.owner_key, &other, "20260101T000002Z");
    // Junk under the run's prefix.
    world.push_files(&run, "not-a-decision", b"{}", b"");
    let reply = model.one(Call::send("next"));
    let mut seen = outcomes(&reply);
    seen.sort();
    assert_eq!(
        seen,
        ["remote-invalid", "remote-key", "remote-run"],
        "{reply}"
    );
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    // Each ref is checked once.
    let again = model.one(Call::send("status"));
    assert!(again.get("remoteDecisions").is_none(), "{again}");

    // The owner signs an approval, then the agent changes the spec before it is read.
    let clone = world.owner_clone("approve");
    let key = world.owner_key.to_str().unwrap();
    let signed = world.owner(
        &clone,
        &[
            "approve", "--remote", "feature", "--run", &run, "--key", key,
        ],
        "approve",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    assert!(signed.get("notice").is_none(), "{signed}");
    let spec = model
        .repo
        .join(format!(".adlc/changes/{run_folder}/spec.md"));
    let changed = std::fs::read_to_string(&spec).unwrap().replacen(
        "Keep exported rows readable.",
        "Keep exported rows and headers readable.",
        1,
    );
    std::fs::write(&spec, changed).unwrap();
    run_git(
        &model.repo,
        &[],
        &[
            "commit",
            "-q",
            "--no-gpg-sign",
            "-am",
            "chore(plan): update plan files",
        ],
    );
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["remote-plan"], "{reply}");
    assert!(approval(&model.repo, &run).is_none());

    // The owner reads the changed plan and signs again.
    let packet = model.one(Call::send("next"));
    assert_eq!(packet["approveElsewhere"]["branchPushed"], true, "{packet}");
    assert_eq!(
        plan_commits(&model.repo),
        1,
        "approveElsewhere folds the changed plan into one plan commit"
    );
    let signed = world.owner(
        &clone,
        &[
            "approve", "--remote", "feature", "--run", &run, "--key", key,
        ],
        "approve",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    // The signed approval needs nothing more from the agent, so the same `next` closes
    // `plan-approval` (contract §7.1, "After the approval is signed").
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    let (commit, statement) = approval(&model.repo, &run).unwrap();
    assert_eq!(
        adlc_evidence::actor(&model.repo, &commit).unwrap(),
        "person"
    );
    assert_eq!(
        adlc_evidence::approval_source(&model.repo, &commit).unwrap(),
        Some(adlc_evidence::ApprovalSource::Remote)
    );
    let evidence = statement["predicate"]["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 4, "{statement}");
    assert_eq!(evidence[3]["name"], "remote-decision");
    assert!(
        model
            .log(&run)
            .iter()
            .any(|event| event["event"] == "plan-approved"
                && event["decision"] == signed["decision"])
    );
}

/// Execute the signing vectors' leader calls in the run's repository. Their empty
/// parameters refuse; then use the same calls with the fields each kind requires.
fn leader_signing_vectors() {
    let Some(world) = World::for_pages("leader-signing-vectors") else {
        return;
    };
    let (mut model, run) = world.run_at_approval("leader-signing-vectors");
    let packet = model.one(Call::send("next"));
    assert_eq!(packet["approveElsewhere"]["branchPushed"], true, "{packet}");

    let env = world.page_env(&model.repo, &world.owner_key);
    let env: Vec<(&str, &str)> = env
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect();
    let mut serve =
        adlc_conformance::core::Serve::start_with_env(Path::new(support::BIN), &model.repo, &env)
            .unwrap();
    let wait = std::time::Duration::from_secs(60);
    let mut ask = |session: &str, mut request: Value| {
        request["id"] = json!("leader-vector");
        request["session"] = json!(session);
        serve.ask(&request.to_string(), wait).unwrap()
    };
    for session in ["leader", "unrelated"] {
        let root = ask(
            session,
            json!({"op":"tool-before","parentSession":null,"tool":"read","args":{"filePath":"README.md"}}),
        );
        assert_eq!(root["ok"], true, "{root}");
    }
    let linked = ask(
        "s-1",
        json!({"op":"tool-before","parentSession":null,"leaderSession":"leader","tool":"read","args":{"filePath":"README.md"}}),
    );
    assert_eq!(linked["ok"], true, "{linked}");
    let git = adlc::git::discover(&model.repo).unwrap();
    let state = adlc::state::load(&git.common_dir, &run).unwrap();
    assert_eq!(state.session, "s-1");
    assert!(adlc::state::is_self_or_ancestor(
        &git.common_dir,
        "s-1",
        "leader"
    ));
    assert!(!adlc::state::is_self_or_ancestor(
        &git.common_dir,
        "s-1",
        "unrelated"
    ));

    let file = "planning/owner-ask.jsonl";
    for (id, kind, params) in [
        (
            "owner-ask.confirm-grant",
            "grant",
            json!({"scope":"all","expires":"8h"}),
        ),
        (
            "owner-ask.confirm-remote-decision",
            "remote-decision",
            json!({"action":"approve","branch":"feature"}),
        ),
    ] {
        let mut cases = adlc_conformance::vectors::load(file)
            .unwrap()
            .into_iter()
            .filter(|case| case.id() == id);
        let case = cases.next().unwrap_or_else(|| panic!("missing {id}"));
        assert!(cases.next().is_none(), "duplicate {id}");
        adlc_conformance::schema::check_vector(file, &case.value).unwrap();
        let confirmation = case.get("confirmation");
        assert_eq!(confirmation["kind"], kind, "{id}");
        assert_eq!(confirmation["params"], json!({}), "{id}");
        let choice = &case.get("expect")["options"][0];
        assert_eq!(choice["label"], "Yes", "{id}");
        let mut request = choice["leaderCall"].clone();
        assert_eq!(request["kind"], "remote-run", "{id}");
        assert_eq!(request["params"]["action"], "confirm", "{id}");
        assert_eq!(request["params"]["run"], "$run", "{id}");
        assert_eq!(request["params"]["kind"], "$kind", "{id}");
        assert_eq!(request["params"]["params"], "$params", "{id}");
        request["params"]["run"] = json!(run);
        request["params"]["kind"] = confirmation["kind"].clone();
        request["params"]["params"] = confirmation["params"].clone();
        let action = request.as_object_mut().unwrap().remove("action").unwrap();
        request["op"] = action;

        let empty = ask("leader", request.clone());
        assert_eq!(empty["refusal"]["code"], "bad-request", "{id}: {empty}");
        assert!(empty.get("confirmPage").is_none(), "{id}: {empty}");
        request["params"]["params"] = params;
        let unrelated = ask("unrelated", request.clone());
        assert_eq!(
            unrelated["refusal"]["code"], "confirmation-session",
            "{id}: {unrelated}"
        );
        assert!(unrelated.get("confirmPage").is_none(), "{id}: {unrelated}");
        let prompt = ask("leader", request);
        if kind == "grant" {
            // The leader is included in the child's open run and cannot request a grant.
            assert_eq!(
                prompt["refusal"]["code"], "confirmation-session",
                "{id}: {prompt}"
            );
            assert!(prompt.get("confirmPage").is_none(), "{id}: {prompt}");
            assert!(run_git(&world.bare, &[], &["for-each-ref", "refs/adlc/grants"]).is_empty());
            continue;
        }

        assert_eq!(prompt["ok"], true, "{id}: {prompt}");
        assert!(prompt["forward"].is_string(), "{id}: {prompt}");
        let other = world.owner_click_as(
            &model.repo,
            &world.owner_key,
            "unrelated",
            &prompt,
            "Yes, sign this decision",
        );
        assert_eq!(other["refusal"]["code"], "confirmation-session", "{other}");
        let signed = world.owner_click_as(
            &model.repo,
            &world.owner_key,
            "leader",
            &prompt,
            "Yes, sign this decision",
        );
        assert_eq!(signed["ok"], true, "{signed}");
        assert_eq!(signed["kind"], kind, "{signed}");
        assert_eq!(signed["action"], "approve", "{signed}");
        let replay = world.owner_click_as(
            &model.repo,
            &world.owner_key,
            "leader",
            &prompt,
            "Yes, sign this decision",
        );
        assert_ne!(replay["ok"], true, "{replay}");
        let applied = model.one(Call::send("next"));
        assert_eq!(outcomes(&applied), ["applied"], "{applied}");
        let (commit, _) = approval(&model.repo, &run).unwrap();
        assert_eq!(
            adlc_evidence::approval_source(&model.repo, &commit).unwrap(),
            Some(adlc_evidence::ApprovalSource::Remote)
        );
    }
}

#[test]
fn the_owner_signs_a_remote_approval_on_the_core_page_in_a_chat_on_their_own_clone() {
    let Some(world) = World::for_pages("remote-page") else {
        return;
    };
    let (mut model, run) = world.run_at_approval("remote-page");
    let packet = model.one(Call::send("next"));
    let page = &packet["approveElsewhere"]["confirm"]["approve"];
    assert_eq!(page["kind"], "remote-decision", "{packet}");
    assert_eq!(
        page["params"],
        json!({"action":"approve","run":run,"branch":"feature"}),
        "{packet}"
    );
    let instruction = packet["instruction"].as_str().unwrap();
    let at_page = instruction
        .find("kind remote-decision")
        .unwrap_or_else(|| panic!("{instruction}"));
    let at_command = instruction.find("adlc-next approve --remote").unwrap();
    assert!(
        at_page < at_command,
        "the page comes before the command: {instruction}"
    );
    let clone = world.owner_clone("page");

    // A key that the run base does not list shows no page.
    let refused = world.owner_page(&clone, &world.agent_key, &page["params"]);
    assert_eq!(refused["refusal"]["code"], "remote-key", "{refused}");
    assert!(refused.get("confirmPage").is_none(), "{refused}");

    // With the owner's key, the page shows what the terminal command shows.
    let prompt = world.owner_page(&clone, &world.owner_key, &page["params"]);
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    for shown in [
        "Sign this approve decision with your SSH key",
        &format!("Run: {run}"),
        "Branch: feature at ",
        "Gated signals that this approval covers: sensitive-code",
        "Agent&#39;s reason (unverified): The owner approves from their own clone.",
    ] {
        assert!(html.contains(shown), "{shown}: {html}");
    }
    // Asking signs nothing.
    let reply = model.one(Call::send("next"));
    assert!(reply.get("remoteDecisions").is_none(), "{reply}");
    // Another chat cannot click, and relayed words do not confirm this kind.
    let other = world.owner_click_as(
        &clone,
        &world.owner_key,
        "someone-else",
        &prompt,
        "Yes, sign this decision",
    );
    assert_eq!(other["refusal"]["code"], "confirmation-session", "{other}");
    let relayed = world.owner_request(
        &clone,
        &world.owner_key,
        json!({"op":"confirm","kind":"remote-decision","params":page["params"],"reply":"yes, sign it"}),
    );
    assert_eq!(relayed["refusal"]["code"], "confirmation-kind", "{relayed}");
    // A key that changed after the page was shown signs nothing.
    let swapped = world.owner_click(&clone, &world.agent_key, &prompt, "Yes, sign this decision");
    assert_eq!(
        swapped["refusal"]["code"], "confirmation-stale",
        "{swapped}"
    );
    // A key with a passphrase that no SSH agent holds shows no page.
    let locked = world.dir.path.join("locked");
    let made = std::process::Command::new("ssh-keygen")
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            "synthetic-phrase",
            "-C",
            "synthetic",
            "-f",
        ])
        .arg(&locked)
        .status()
        .unwrap();
    assert!(made.success());
    // The owner lists the key on origin's default branch, so only its passphrase stops it.
    let public = std::fs::read_to_string(locked.with_extension("pub")).unwrap();
    let config_path = clone.join(".adlc/config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    config["humanGates"]["grantKeys"]
        .as_array_mut()
        .unwrap()
        .push(json!(public.trim()));
    std::fs::write(&config_path, config.to_string()).unwrap();
    run_git(
        &clone,
        &[],
        &["commit", "-q", "--no-gpg-sign", "-am", "List a key"],
    );
    run_git(
        &clone,
        &world.env(),
        &["push", "-q", "origin", "HEAD:master"],
    );
    let refused = world.owner_page(&clone, &locked, &page["params"]);
    assert_eq!(refused["refusal"]["code"], "remote-key", "{refused}");
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("passphrase"),
        "{refused}"
    );
    let prompt = world.owner_page(&clone, &world.owner_key, &page["params"]);
    let cancelled = world.owner_click(&clone, &world.owner_key, &prompt, "Do not sign");
    assert_eq!(
        cancelled["refusal"]["code"], "confirmation-cancelled",
        "{cancelled}"
    );
    let prompt = world.owner_page(&clone, &world.owner_key, &page["params"]);
    let signed = world.owner_click(&clone, &world.owner_key, &prompt, "Yes, sign this decision");
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(signed["action"], "approve", "{signed}");
    assert_eq!(signed["kind"], "remote-decision", "{signed}");
    let replay = world.owner_click(&clone, &world.owner_key, &prompt, "Yes, sign this decision");
    assert_ne!(replay["ok"], true, "{replay}");

    // The agent's core reads the decision from origin and signs the remote approval.
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    assert_ne!(reply["step"], "plan-approval", "{reply}");
    let (commit, _) = approval(&model.repo, &run).unwrap();
    assert_eq!(
        adlc_evidence::approval_source(&model.repo, &commit).unwrap(),
        Some(adlc_evidence::ApprovalSource::Remote)
    );
    leader_signing_vectors();
}

#[test]
fn the_owner_signs_a_grant_on_the_core_page_and_a_run_starts_with_it() {
    let Some(world) = World::for_pages("grant-page") else {
        return;
    };
    // The run's chat holds an open run, so it cannot ask for a grant.
    let (mut model, _) = world.started("grant-page", json!({}));
    let held = model.one(Call::send_with(
        "confirm",
        json!({"kind":"grant","params":{"scope":"all","expires":"8h"},"reason":"For later runs."}),
    ));
    assert_eq!(held["refusal"]["code"], "confirmation-session", "{held}");

    // A top-level chat of the owner's clone without a run asks; the page shows the grant.
    let clone = world.owner_clone("grant");
    let env = world.page_env(&clone, &world.owner_key);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let mut serve =
        adlc_conformance::core::Serve::start_with_env(Path::new(support::BIN), &clone, &env)
            .unwrap();
    let wait = std::time::Duration::from_secs(60);
    let mut ask = |id: &str, request: Value| {
        let mut request = request;
        request["id"] = json!(id);
        request["session"] = json!("owner");
        serve.ask(&request.to_string(), wait).unwrap()
    };
    let root = ask(
        "r-1",
        json!({"op":"tool-before","parentSession":null,"tool":"read","args":{"filePath":"README.md"}}),
    );
    assert_eq!(root["ok"], true, "{root}");
    let bad = ask(
        "r-2",
        json!({"op":"confirm","kind":"grant","params":{"scope":"all","expires":"90d"},"reason":"Too long."}),
    );
    assert_eq!(bad["refusal"]["code"], "bad-request", "{bad}");
    let prompt = ask(
        "r-3",
        json!({"op":"confirm","kind":"grant","params":{"scope":"planApproval.sensitive-code","expires":"8h"},
            "reason":"The owner trusts the rules for sensitive plans today."}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    for shown in [
        "Sign a run grant for acme/app.",
        "Gates: planApproval.sensitive-code",
        "Lasts: 8h from the click",
        "One run at a time",
        "with the source chat",
    ] {
        assert!(html.contains(shown), "{shown}: {html}");
    }
    let signed = world.owner_click(&clone, &world.owner_key, &prompt, "Yes, sign this grant");
    assert_eq!(signed["ok"], true, "{signed}");
    let id = signed["grant"].as_str().unwrap();
    let message = run_git(
        &clone,
        &[],
        &[
            "log",
            "-1",
            "--format=%B",
            &format!("refs/adlc/grants/{id}"),
        ],
    );
    assert!(message.contains("Adlc-Actor: person"), "{message}");
    assert!(message.contains("Adlc-Approval-Source: chat"), "{message}");
    let replay = world.owner_click(&clone, &world.owner_key, &prompt, "Yes, sign this grant");
    assert_ne!(replay["ok"], true, "{replay}");

    // A run in the owner's clone starts with the grant.
    run_git(&clone, &[], &["checkout", "-q", "-b", "granted"]);
    let started = ask(
        "r-4",
        json!({"op":"start","request":"Export rows as text","grant":id}),
    );
    assert_eq!(started["ok"], true, "{started}");
    let status = ask("r-5", json!({"op":"status"}));
    assert_eq!(status["grant"]["id"], id, "{status}");
}

#[test]
fn a_damaged_record_of_seen_decisions_refuses_and_is_not_rewritten() {
    let Some(world) = World::new("remote-seen") else {
        return;
    };
    let (mut model, run) = world.run_at_approval("remote-seen");
    model.one(Call::send("next"));
    let seen = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/remote.json"));
    // A cut record reads as no record at all only when the file is missing.
    let damaged = br#"{"entries":[{"name":"20260101T000000Z-remote-0123"#;
    std::fs::write(&seen, damaged).unwrap();
    let clone = world.owner_clone("seen");
    let key = world.owner_key.to_str().unwrap();
    let approve = [
        "approve", "--remote", "feature", "--run", &run, "--key", key,
    ];
    let signed = world.owner(&clone, &approve, "approve");
    assert_eq!(signed["ok"], true, "{signed}");
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["state-io"], "{reply}");
    assert!(approval(&model.repo, &run).is_none());
    assert_eq!(std::fs::read(&seen).unwrap(), damaged);
    // A record that is not a file refuses too.
    std::fs::remove_file(&seen).unwrap();
    std::fs::create_dir(&seen).unwrap();
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["state-io"], "{reply}");
    assert!(approval(&model.repo, &run).is_none());
    // Only a missing record is empty.
    std::fs::remove_dir(&seen).unwrap();
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
}

#[test]
fn a_remote_approval_covers_only_the_gated_signals_that_the_owner_signed() {
    let Some(world) = World::new("remote-signals") else {
        return;
    };
    // A run with signal state: its approval statement records the run's signals.
    let (mut model, run) = world.run_at_approval_on(Model::signal_driven("remote-signals"));
    model.one(Call::send("next"));
    let clone = world.owner_clone("signals");
    let key = world.owner_key.to_str().unwrap();
    let approve = [
        "approve", "--remote", "feature", "--run", &run, "--key", key,
    ];
    // The owner signs the gated signal that the plan's ticket records.
    let signed = world.owner(&clone, &approve, "approve");
    assert_eq!(signed["ok"], true, "{signed}");
    let reference = format!(
        "refs/adlc/remote/{run}/{}",
        signed["ref"].as_str().unwrap().rsplit('/').next().unwrap()
    );
    let bytes = run_git(
        &world.bare,
        &[],
        &[
            "show",
            &format!("{}:decision.json", signed["commit"].as_str().unwrap()),
        ],
    );
    let mut decision: Value = serde_json::from_str(&bytes).unwrap();
    assert_eq!(decision["signals"], json!(["sensitive-code"]), "{decision}");
    run_git(&world.bare, &[], &["update-ref", "-d", &reference]);

    // The same approval with an empty list, or without the key, covers no gated signal.
    for (at, signals) in [(1, Some(json!([]))), (2, None)] {
        match signals {
            Some(signals) => decision["signals"] = signals,
            None => {
                decision.as_object_mut().unwrap().remove("signals");
            }
        }
        decision["nonce"] = json!(format!("{at}").repeat(32));
        world.push_signed(
            &run,
            &world.owner_key,
            &decision,
            &format!("20260101T00000{at}Z"),
        );
        let reply = model.one(Call::send("next"));
        assert_eq!(outcomes(&reply), ["remote-signals"], "{reply}");
        assert!(approval(&model.repo, &run).is_none());
    }

    // The owner's own command signs it, and the approval records it.
    let signed = world.owner(&clone, &approve, "approve");
    assert_eq!(signed["ok"], true, "{signed}");
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    let (_, statement) = approval(&model.repo, &run).unwrap();
    // The statement carries the time at which ADLC checked the decision.
    let checked = model
        .log(&run)
        .into_iter()
        .rfind(|event| event["event"] == "remote-decision" && event["outcome"] == "applied")
        .unwrap();
    assert_eq!(statement["predicate"]["time"], checked["at"], "{checked}");
    assert!(
        statement["predicate"]["signals"]
            .as_array()
            .unwrap()
            .contains(&json!("sensitive-code")),
        "{statement}"
    );
}

#[test]
fn a_ref_in_one_namespace_does_not_hide_a_decision_of_the_same_name_in_the_other() {
    let Some(world) = World::new("remote-shadow") else {
        return;
    };
    let (mut model, run) = world.run_at_approval("remote-shadow");
    model.one(Call::send("next"));
    // The owner's stop, signed but not pushed yet.
    let decision = fresh_stop(&run);
    let bytes = format!("{decision}\n");
    let file = world.dir.path.join("shadowed.json");
    std::fs::write(&file, &bytes).unwrap();
    let signed = std::process::Command::new("ssh-keygen")
        .args(["-q", "-Y", "sign", "-n", "adlc-next-remote", "-f"])
        .arg(&world.owner_key)
        .arg(&file)
        .status()
        .unwrap();
    assert!(signed.success());
    let signature = std::fs::read(world.dir.path.join("shadowed.json.sig")).unwrap();
    let name = format!(
        "20260101T000001Z-{}",
        adlc_signals::remote::id(bytes.as_bytes())
    );
    // Junk under the same name in the canonical namespace is checked and refused first.
    world.push_files(&run, &name, b"{}", b"");
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["remote-invalid"], "{reply}");
    // The genuine decision under that name in the branch mirror is still checked.
    world.push_files_to(
        &format!("refs/heads/adlc/remote/{run}/{name}"),
        bytes.as_bytes(),
        &signature,
    );
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    assert_eq!(reply["status"], "stopped", "{reply}");
}

#[test]
fn the_owner_stops_and_archives_a_run_and_a_replayed_decision_is_refused() {
    let Some(world) = World::new("remote-stop") else {
        return;
    };
    let (mut model, run) = world.run_at_approval("remote-stop");
    let clone = world.owner_clone("stop");
    let key = world.owner_key.to_str().unwrap();
    // A decision that expired is refused.
    let mut expired = stop_decision(&run);
    expired["nonce"] = json!("33333333333333333333333333333333");
    world.push_signed(&run, &world.owner_key, &expired, "20260101T000003Z");
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["remote-expired"], "{reply}");

    let signed = world.owner(
        &clone,
        &["stop", "--remote", "--run", &run, "--key", key],
        "stop",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    assert_eq!(reply["status"], "stopped", "{reply}");
    assert!(model.log(&run).iter().any(|event| {
        event["request"]["source"] == "remote-signed"
            && event["request"]["decision"] == signed["decision"]
    }));

    // The same decision file under a newer ref name is a replay.
    let commit = run_git(
        &world.bare,
        &[],
        &[
            "rev-parse",
            &format!(
                "refs/adlc/remote/{run}/{}",
                signed["ref"].as_str().unwrap().rsplit('/').next().unwrap()
            ),
        ],
    );
    let id = signed["decision"].as_str().unwrap();
    run_git(
        &world.bare,
        &[],
        &[
            "update-ref",
            &format!("refs/adlc/remote/{run}/29990101T000000Z-{id}"),
            &commit,
        ],
    );
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["remote-used"], "{reply}");

    let signed = world.owner(
        &clone,
        &["archive", "--remote", "--run", &run, "--key", key],
        "archive",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    let reply = model.one(Call::send("status"));
    assert_eq!(reply["status"], "archived", "{reply}");
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    let common = run_git(&model.repo, &[], &["rev-parse", "--git-common-dir"]);
    assert!(
        model
            .repo
            .join(common)
            .join(format!("adlc-next/archive/{run}/state"))
            .is_dir()
    );
}

#[test]
fn the_owner_command_needs_a_terminal() {
    let output = adlc_conformance::core::clean_command(support::BIN)
        .args(["stop", "--remote", "--run", OTHER_RUN])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        reply["refusal"]["code"], "person-remote-required",
        "{reply}"
    );
}

#[test]
fn the_owner_reopen_needs_a_terminal_and_item_ids() {
    let output = adlc_conformance::core::clean_command(support::BIN)
        .args([
            "reopen",
            "--remote",
            "--run",
            OTHER_RUN,
            "review-comment-61",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        reply["refusal"]["code"], "person-remote-required",
        "{reply}"
    );
    for args in [
        vec!["reopen", "--remote", "--run", OTHER_RUN],
        vec!["reopen", "--remote", "review-comment-61"],
        vec![
            "reopen", "--remote", "--run", OTHER_RUN, "--force", "check-31",
        ],
        vec![
            "--session",
            "s",
            "reopen",
            "--remote",
            "--run",
            OTHER_RUN,
            "check-31",
        ],
    ] {
        let output = adlc_conformance::core::clean_command(support::BIN)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn the_owner_answers_a_handover_from_another_clone_only_at_its_generation() {
    let Some(world) = World::new("remote-answer") else {
        return;
    };
    let (mut model, run) = world.run_at_handover("remote-answer");
    let packet = model.one(Call::send("next"));
    let (first, retry) = answer_command(&packet, "retry");
    assert_eq!(
        retry,
        [
            "answer",
            "--remote",
            "--run",
            run.as_str(),
            "--generation",
            first.as_str(),
            "--answers",
            "0",
            "handover-plan",
            "retry"
        ],
        "{packet}"
    );
    assert!(
        packet["instruction"]
            .as_str()
            .is_some_and(|text| text.contains("adlc-next answer --remote")),
        "{packet}"
    );
    // A relay to another session goes without the commands, which a message tool refuses.
    let relay = packet["answerElsewhere"]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        relay.contains("To pass the question to another session")
            && relay.contains("without the commands"),
        "{packet}"
    );
    // The generation stays while the same question is open.
    let again = model.one(Call::send("status"));
    assert_eq!(answer_command(&again, "retry").0, first, "{again}");

    // An agent with push rights signs with an unlisted key. A listed key's answer names a
    // generation that ADLC never showed, as a guess at a later handover would.
    let forged = fresh_answer(&run, &first, 0, "retry", "44444444444444444444444444444444");
    world.push_signed(&run, &world.agent_key, &forged, "20260101T000004Z");
    let guessed = fresh_answer(
        &run,
        "000000000000",
        0,
        "retry",
        "55555555555555555555555555555555",
    );
    world.push_signed(&run, &world.owner_key, &guessed, "20260101T000005Z");
    let reply = model.one(Call::send("next"));
    let mut seen = outcomes(&reply);
    seen.sort();
    assert_eq!(seen, ["remote-generation", "remote-key"], "{reply}");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");

    // The owner signs retry with the command from the packet.
    let clone = world.owner_clone("answer");
    let key = world.owner_key.to_str().unwrap();
    let mut args: Vec<&str> = retry.iter().map(String::as_str).collect();
    args.extend(["--key", key]);
    let signed = world.owner(&clone, &args, "retry");
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(signed["action"], "answer", "{signed}");
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert!(reply.get("answerElsewhere").is_none(), "{reply}");
    assert!(model.log(&run).iter().any(|event| {
        event["request"]["source"] == "remote"
            && event["request"]["decision"] == signed["decision"]
            && event["request"]["question"] == "handover-plan"
            && event["request"]["answers"] == 0
    }));
    let common = run_git(&model.repo, &[], &["rev-parse", "--git-common-dir"]);
    let state: Value = serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(&common)
                .join(format!("adlc-next/runs/{run}/state.json")),
        )
        .unwrap(),
    )
    .unwrap();
    let answers = state["answers"].as_array().unwrap();
    assert!(
        answers
            .iter()
            .any(|answer| answer["question"] == "handover-plan"
                && answer["text"] == "retry"
                && answer["by"] == "owner"),
        "{state}"
    );

    // The same question opens again, with a new generation.
    open_handover(&mut model);
    let packet = model.one(Call::send("next"));
    let (second, stop) = answer_command(&packet, "stop");
    assert_ne!(second, first, "{packet}");
    // The applied decision under a newer ref name is a replay, and a new decision for the
    // first generation answers nothing.
    let commit = run_git(
        &world.bare,
        &[],
        &[
            "rev-parse",
            &format!(
                "refs/adlc/remote/{run}/{}",
                signed["ref"].as_str().unwrap().rsplit('/').next().unwrap()
            ),
        ],
    );
    let id = signed["decision"].as_str().unwrap();
    run_git(
        &world.bare,
        &[],
        &[
            "update-ref",
            &format!("refs/adlc/remote/{run}/29990101T000000Z-{id}"),
            &commit,
        ],
    );
    let stale = fresh_answer(&run, &first, 0, "stop", "66666666666666666666666666666666");
    world.push_signed(&run, &world.owner_key, &stale, "20260101T000006Z");
    let reply = model.one(Call::send("next"));
    let mut seen = outcomes(&reply);
    seen.sort();
    assert_eq!(seen, ["remote-generation", "remote-used"], "{reply}");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");

    // The owner stops the run at the second generation.
    let mut args: Vec<&str> = stop.iter().map(String::as_str).collect();
    args.extend(["--key", key]);
    let signed = world.owner(&clone, &args, "stop");
    assert_eq!(signed["ok"], true, "{signed}");
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    assert_eq!(reply["status"], "stopped", "{reply}");
    // The stop leaves the record of a local stop: the owner's stop at the handover, the
    // answer, the log request and the run record.
    assert_eq!(
        reply["stopped"],
        json!({"by":"owner","moment":"handover-plan","policy":"stop","question":"handover-plan",
            "reason":"The owner chose to stop at handover-plan."}),
        "{reply}"
    );
    let log = model.log(&run);
    assert!(log.iter().any(|event| {
        event["request"]["op"] == "answer"
            && event["request"]["source"] == "remote"
            && event["request"]["decision"] == signed["decision"]
            && event["request"]["answers"] == 1
    }));
    assert!(
        log.iter()
            .any(|event| event["event"] == "run-record" && event["moment"] == "stop"),
        "{log:?}"
    );
}

#[test]
fn a_rewritten_generation_does_not_let_an_old_decision_answer_a_later_handover() {
    let Some(world) = World::new("remote-answer-tamper") else {
        return;
    };
    let (mut model, run) = world.run_at_handover("remote-answer-tamper");
    let packet = model.one(Call::send("next"));
    let (first, retry) = answer_command(&packet, "retry");
    // The owner signs two retries for the first handover. The first applies; the agent
    // hides the second from origin before ADLC reads it.
    let clone = world.owner_clone("answer-tamper");
    let key = world.owner_key.to_str().unwrap();
    let mut args: Vec<&str> = retry.iter().map(String::as_str).collect();
    args.extend(["--key", key]);
    let signed = world.owner(&clone, &args, "retry");
    assert_eq!(signed["ok"], true, "{signed}");
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    let hidden = fresh_answer(&run, &first, 0, "retry", "77777777777777777777777777777777");

    // The handover opens again. An agent that gets past the guard rewrites the
    // generation of the new instance to the old value.
    open_handover(&mut model);
    let packet = model.one(Call::send("next"));
    assert_ne!(answer_command(&packet, "retry").0, first, "{packet}");
    let common = run_git(&model.repo, &[], &["rev-parse", "--git-common-dir"]);
    let file = model
        .repo
        .join(&common)
        .join(format!("adlc-next/runs/{run}/remote-questions.json"));
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["entries"][0]["answers"], 1, "{saved}");
    saved["entries"][0]["generation"] = json!(first);
    std::fs::write(&file, saved.to_string()).unwrap();

    // The applied decision again, under a newer ref name: its id was used.
    let commit = run_git(
        &world.bare,
        &[],
        &[
            "rev-parse",
            &format!(
                "refs/adlc/remote/{run}/{}",
                signed["ref"].as_str().unwrap().rsplit('/').next().unwrap()
            ),
        ],
    );
    let id = signed["decision"].as_str().unwrap();
    run_git(
        &world.bare,
        &[],
        &[
            "update-ref",
            &format!("refs/adlc/remote/{run}/29990101T000000Z-{id}"),
            &commit,
        ],
    );
    // The hidden decision, pushed now: the generation matches the rewritten file, but it
    // names the answer count of the first instance.
    world.push_signed(&run, &world.owner_key, &hidden, "29990101T000001Z");
    let reply = model.one(Call::send("next"));
    let mut seen = outcomes(&reply);
    seen.sort();
    assert_eq!(seen, ["remote-generation", "remote-used"], "{reply}");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    let state: Value = serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(&common)
                .join(format!("adlc-next/runs/{run}/state.json")),
        )
        .unwrap(),
    )
    .unwrap();
    let retries = state["answers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|answer| answer["question"] == "handover-plan")
        .count();
    assert_eq!(retries, 1, "{state}");
}

#[test]
fn a_typed_word_other_than_the_answer_signs_nothing() {
    let Some(world) = World::new("remote-answer-word") else {
        return;
    };
    let (mut model, run) = world.run_at_handover("remote-answer-word");
    let packet = model.one(Call::send("next"));
    let (_, retry) = answer_command(&packet, "retry");
    let clone = world.owner_clone("answer-word");
    let key = world.owner_key.to_str().unwrap();
    let mut args: Vec<&str> = retry.iter().map(String::as_str).collect();
    args.extend(["--key", key]);
    let signed = world.owner(&clone, &args, "stop");
    assert_eq!(signed["ok"], false, "{signed}");
    let reply = model.one(Call::send("next"));
    assert!(reply.get("remoteDecisions").is_none(), "{reply}");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
    assert!(
        !model
            .log(&run)
            .iter()
            .any(|event| event["request"]["source"] == "remote-signed"),
        "nothing was signed or applied"
    );
}

#[test]
fn the_owner_answer_needs_a_terminal_and_one_question_and_answer() {
    let output = adlc_conformance::core::clean_command(support::BIN)
        .args([
            "answer",
            "--remote",
            "--run",
            OTHER_RUN,
            "--generation",
            "0123456789ab",
            "--answers",
            "0",
            "handover-plan",
            "retry",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        reply["refusal"]["code"], "person-remote-required",
        "{reply}"
    );
    for args in [
        vec![
            "answer",
            "--remote",
            "--run",
            OTHER_RUN,
            "handover-plan",
            "retry",
        ],
        vec![
            "answer",
            "--remote",
            "--run",
            OTHER_RUN,
            "--generation",
            "0123456789ab",
            "handover-plan",
            "retry",
        ],
        vec![
            "answer",
            "--remote",
            "--run",
            OTHER_RUN,
            "--generation",
            "0123456789ab",
            "--answers",
            "-1",
            "handover-plan",
            "retry",
        ],
        vec![
            "answer",
            "--remote",
            "--run",
            OTHER_RUN,
            "--generation",
            "0123456789ab",
            "handover-plan",
        ],
        vec![
            "answer",
            "--remote",
            "--run",
            OTHER_RUN,
            "--generation",
            "0123456789ab",
            "handover-plan",
            "retry",
            "now",
        ],
        vec![
            "answer",
            "--remote",
            "--generation",
            "0123456789ab",
            "handover-plan",
            "retry",
        ],
    ] {
        let output = adlc_conformance::core::clean_command(support::BIN)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}

/// A release core installed from another machine (contract §7.2, "Remote decisions", action
/// `update-core`). A stub `gh` serves a synthetic release, and the agent's core runs from a
/// copy of the built binary, so the copy is what the install replaces.
#[cfg(unix)]
mod update_core {
    use super::*;
    use sha2::{Digest, Sha256};

    const VERSION: &str = "9.9.9";
    /// A release older than any core under test.
    const OLD: &str = "0.0.1";

    fn old_binary() -> String {
        NEW_BINARY.replace(VERSION, OLD)
    }

    const GH: &str = r#"#!/bin/sh
F="$UPDATE_FIXTURES"
case "$1" in
api)
  case "$2" in
    */releases/tags/*)
      t="${2##*/}"
      if [ -f "$F/tag-$t.json" ]; then cat "$F/tag-$t.json"; else echo "gh: Not Found (HTTP 404)" >&2; exit 1; fi ;;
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

    // The release reports its own version and doctor result, then delegates serve to ADLC
    // under test so a restarted process can check the recorded decisions.
    const NEW_BINARY: &str = "#!/bin/sh\ncase \"$1\" in\n  --version) echo \"adlc-next 9.9.9\" ;;\n  doctor) echo OK ;;\n  serve) exec \"$UPDATE_TEST_CORE\" \"$@\" ;;\nesac\n";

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

    /// A synthetic release `v9.9.9` for this computer, the stub `gh`, and a copy of ADLC.
    struct Bed {
        root: PathBuf,
        installed: PathBuf,
        /// `sha256:` and the digest of the executable in the release archive.
        binary: String,
    }

    impl Bed {
        fn new(world: &World, label: &str) -> Self {
            let root = world.dir.path.join(format!("bed-{label}"));
            for folder in ["install", "stubs", "tmp", "fixtures/assets", "pack"] {
                std::fs::create_dir_all(root.join(folder)).unwrap();
            }
            let installed = root.join("install/adlc-next");
            // The install renames a new file over this path and never writes it in place.
            adlc_conformance::fixture::link_or_copy(Path::new(support::BIN), &installed).unwrap();
            support::write_executable_in_checkout(&root.join("stubs/gh"), GH, 0o755);
            // Two releases share one checksum file: the new one and one older than any core.
            let mut sums = String::new();
            for (version, script) in [(VERSION, NEW_BINARY.to_owned()), (OLD, old_binary())] {
                let pack = root.join(format!("pack-{version}"));
                std::fs::create_dir_all(&pack).unwrap();
                support::write_executable_in_checkout(&pack.join("adlc-next"), &script, 0o755);
                let name = format!("adlc-next-{version}-{}.tar.gz", platform());
                let archive = root.join("fixtures/assets").join(&name);
                let status = std::process::Command::new("tar")
                    .arg("-czf")
                    .arg(&archive)
                    .arg("-C")
                    .arg(&pack)
                    .arg("adlc-next")
                    .status()
                    .unwrap();
                assert!(status.success());
                let sum = sha256(&std::fs::read(&archive).unwrap());
                sums.push_str(&format!("{sum}  {name}\n"));
                std::fs::write(
                    root.join(format!("fixtures/tag-v{version}.json")),
                    format!(
                        r#"{{"tag_name":"v{version}","draft":false,"prerelease":false,"published_at":"2026-11-22T04:07:50Z","assets":[{{"name":"{name}"}},{{"name":"SHA256SUMS"}}]}}"#
                    ),
                )
                .unwrap();
            }
            std::fs::write(root.join("fixtures/assets/SHA256SUMS"), sums).unwrap();
            Self {
                binary: format!("sha256:{}", sha256(NEW_BINARY.as_bytes())),
                root,
                installed,
            }
        }

        /// The variables that put the stub `gh` first on PATH and name the release.
        fn env(&self) -> Vec<(&'static str, String)> {
            vec![
                (
                    "PATH",
                    format!(
                        "{}:{}",
                        self.root.join("stubs").display(),
                        std::env::var("PATH").unwrap_or_default()
                    ),
                ),
                (
                    "UPDATE_FIXTURES",
                    self.root.join("fixtures").display().to_string(),
                ),
                ("UPDATE_TEST_CORE", support::BIN.to_owned()),
                ("TMPDIR", self.root.join("tmp").display().to_string()),
            ]
        }

        /// The agent's core, served from the copy, with origin's synthetic ssh.
        fn agent(&self, world: &World, model: Model) -> Model {
            let mut env = vec![
                ("GIT_SSH_COMMAND", world.ssh.clone()),
                ("GIT_CONFIG_GLOBAL", "/dev/null".into()),
                ("GIT_CONFIG_NOSYSTEM", "1".into()),
                ("GIT_CONFIG_COUNT", "0".into()),
            ];
            env.extend(self.env());
            model.with_binary(self.installed.clone(), env)
        }
    }

    fn fresh_update(run: &str, target: &str, binary: &str, marker: &str, lifetime: u64) -> Value {
        signed_ago(run, target, binary, marker, lifetime, 60)
    }

    /// An update-core decision issued `age` seconds ago.
    fn signed_ago(
        run: &str,
        target: &str,
        binary: &str,
        marker: &str,
        lifetime: u64,
        age: u64,
    ) -> Value {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - (age - 60);
        let tag = if binary == format!("sha256:{}", sha256(old_binary().as_bytes())) {
            OLD
        } else {
            VERSION
        };
        json!({"schema":"adlc.remote/1","repository":"acme/app","run":run,"action":"update-core",
            "question":"update-core","tag":format!("v{tag}"),"target":target,"binary":binary,
            "nonce":marker,"issued":adlc_evidence::timestamp_at(now - 60),
            "expires":adlc_evidence::timestamp_at(now - 60 + lifetime)})
    }

    #[test]
    fn the_owner_installs_a_release_on_the_agents_machine_once() {
        let Some(world) = World::new("remote-update") else {
            return;
        };
        let bed = Bed::new(&world, "install");
        let (model, run) = world.run_at_handover("remote-update");
        let mut model = bed.agent(&world, model);
        let original = std::fs::read(&bed.installed).unwrap();

        // The status reply gives the owner's command with this run and this machine's target.
        let status = model.one(Call::send("status"));
        let command = status["updateElsewhere"]["command"]
            .as_str()
            .unwrap_or_else(|| panic!("no updateElsewhere: {status}"));
        assert_eq!(
            command,
            format!(
                "adlc-next update --remote --run {run} --target {} <tag>",
                platform()
            )
        );

        // The owner's machine reads the release and hashes its executable, then signs.
        let clone = world.owner_clone("remote-update");
        let tag = format!("v{VERSION}");
        let key = world.owner_key.to_str().unwrap();
        let args = [
            "update",
            "--remote",
            "--run",
            &run,
            "--target",
            platform(),
            &tag,
            "--key",
            key,
        ];
        // Any word other than the action's signs nothing.
        let declined = world.owner_with(&clone, &args, "update", &bed.env());
        assert_eq!(declined["refusal"]["code"], "remote-decision", "{declined}");
        let signed = world.owner_with(&clone, &args, "update-core", &bed.env());
        assert_eq!(signed["ok"], true, "{signed}");
        assert_eq!(signed["action"], "update-core", "{signed}");
        assert!(signed.get("notice").is_none(), "{signed}");
        let pushed = signed["ref"].as_str().unwrap().to_owned();
        let commit = run_git(&world.bare, &[], &["rev-parse", &pushed]);
        let bytes = run_git(
            &world.bare,
            &[],
            &["show", &format!("{commit}:decision.json")],
        );
        let decision: Value = serde_json::from_str(&bytes).unwrap();
        assert_eq!(decision["binary"], bed.binary, "{decision}");
        assert_eq!(decision["target"], platform(), "{decision}");
        let lifetime = adlc_signals::remote::seconds(decision["expires"].as_str().unwrap())
            .unwrap()
            - adlc_signals::remote::seconds(decision["issued"].as_str().unwrap()).unwrap();
        assert_eq!(lifetime, 3600, "{decision}");
        assert_eq!(std::fs::read(&bed.installed).unwrap(), original);

        // The agent's core installs exactly that executable at its next status call.
        let reply = model.one(Call::send("status"));
        assert_eq!(outcomes(&reply), ["applied"], "{reply}");
        let entry = &reply["remoteDecisions"][0];
        assert_eq!(entry["action"], "update-core", "{reply}");
        assert_eq!(entry["install"]["installed"], true, "{reply}");
        assert_eq!(entry["install"]["version"], "adlc-next 9.9.9", "{reply}");
        assert_eq!(entry["install"]["doctor"], "passed", "{reply}");
        assert_eq!(
            std::fs::read(&bed.installed).unwrap(),
            NEW_BINARY.as_bytes()
        );

        // The same decision under another ref name counts once.
        let signature = run_git(
            &world.bare,
            &[],
            &["show", &format!("{commit}:decision.json.sig")],
        );
        let id = adlc_signals::remote::id(format!("{bytes}\n").as_bytes());
        world.push_files(
            &run,
            &format!("20990101T000000Z-{id}"),
            format!("{bytes}\n").as_bytes(),
            format!("{signature}\n").as_bytes(),
        );
        // The old serve refuses without handling the request. The harness starts the installed
        // release and retries that same request, keeping the session and request id.
        let request = || Call::send_with("status", json!({"id":"update-replay"}));
        let replaced = model.one(request());
        assert_eq!(replaced["refusal"]["code"], "core-replaced", "{replaced}");
        assert!(replaced.get("remoteDecisions").is_none(), "{replaced}");
        model.replay(vec![Call::Restart {
            session: "s-1".into(),
        }]);
        let replay = model.one(request());
        assert_eq!(outcomes(&replay), ["remote-used"], "{replay}");
        assert_eq!(
            std::fs::read(&bed.installed).unwrap(),
            NEW_BINARY.as_bytes()
        );

        // A decision signed before the applied one never acts, whatever its ref name says: the
        // owner's latest install wins.
        let earlier = signed_ago(
            &run,
            platform(),
            &bed.binary,
            "66666666666666666666666666666666",
            3600,
            600,
        );
        world.push_signed(&run, &world.owner_key, &earlier, "20991231T000000Z");
        let older = model.one(Call::send("status"));
        assert_eq!(outcomes(&older), ["remote-used"], "{older}");
        assert!(
            older["remoteDecisions"][0]["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("already applied an update-core")),
            "{older}"
        );
        assert_eq!(
            std::fs::read(&bed.installed).unwrap(),
            NEW_BINARY.as_bytes()
        );
    }

    #[test]
    fn an_update_decision_for_another_executable_target_or_key_installs_nothing() {
        let Some(world) = World::new("remote-update-refused") else {
            return;
        };
        let bed = Bed::new(&world, "refused");
        let (model, run) = world.run_at_handover("remote-update-refused");
        let mut model = bed.agent(&world, model);
        let original = std::fs::read(&bed.installed).unwrap();
        let other = format!("sha256:{}", "0".repeat(64));
        let wrong_target = if platform() == "x86_64-unknown-linux-musl" {
            "aarch64-apple-darwin"
        } else {
            "x86_64-unknown-linux-musl"
        };
        // A listed key that names another executable, another target or a longer life; an
        // unlisted key that names the release's own executable.
        let cases = [
            (
                fresh_update(
                    &run,
                    platform(),
                    &other,
                    "11111111111111111111111111111111",
                    3600,
                ),
                &world.owner_key,
                "20260101T000001Z",
                "remote-binary",
            ),
            (
                fresh_update(
                    &run,
                    wrong_target,
                    &bed.binary,
                    "22222222222222222222222222222222",
                    3600,
                ),
                &world.owner_key,
                "20260101T000002Z",
                "remote-target",
            ),
            (
                fresh_update(
                    &run,
                    platform(),
                    &bed.binary,
                    "33333333333333333333333333333333",
                    3601,
                ),
                &world.owner_key,
                "20260101T000003Z",
                "remote-invalid",
            ),
            (
                fresh_update(
                    &run,
                    platform(),
                    &bed.binary,
                    "44444444444444444444444444444444",
                    3600,
                ),
                &world.agent_key,
                "20260101T000004Z",
                "remote-key",
            ),
            (
                fresh_update(
                    OTHER_RUN,
                    platform(),
                    &bed.binary,
                    "55555555555555555555555555555555",
                    3600,
                ),
                &world.owner_key,
                "20260101T000005Z",
                "remote-run",
            ),
        ];
        for (decision, key, time, _) in &cases {
            world.push_signed(&run, key, decision, time);
        }
        let reply = model.one(Call::send("status"));
        // Newest first by name.
        let mut expected: Vec<&str> = cases.iter().map(|case| case.3).collect();
        expected.reverse();
        assert_eq!(outcomes(&reply), expected, "{reply}");
        assert_eq!(std::fs::read(&bed.installed).unwrap(), original);
    }

    #[test]
    fn an_older_release_installs_only_when_the_owner_signed_a_downgrade() {
        let Some(world) = World::new("remote-downgrade") else {
            return;
        };
        let bed = Bed::new(&world, "downgrade");
        let (model, run) = world.run_at_handover("remote-downgrade");
        let mut model = bed.agent(&world, model);
        let original = std::fs::read(&bed.installed).unwrap();
        let old = format!("sha256:{}", sha256(old_binary().as_bytes()));
        let plain = signed_ago(
            &run,
            platform(),
            &old,
            "77777777777777777777777777777777",
            3600,
            300,
        );
        world.push_signed(&run, &world.owner_key, &plain, "20260101T000001Z");
        let refused = model.one(Call::send("status"));
        assert_eq!(outcomes(&refused), ["update-older"], "{refused}");
        assert_eq!(std::fs::read(&bed.installed).unwrap(), original);

        // The owner's command shows the choice and signs `downgrade: true`.
        let clone = world.owner_clone("remote-downgrade");
        let tag = format!("v{OLD}");
        let key = world.owner_key.to_str().unwrap();
        let args = [
            "update",
            "--remote",
            "--run",
            &run,
            "--target",
            platform(),
            &tag,
            "--downgrade",
            "--key",
            key,
        ];
        let signed = world.owner_with(&clone, &args, "update-core", &bed.env());
        assert_eq!(signed["ok"], true, "{signed}");
        let commit = run_git(
            &world.bare,
            &[],
            &["rev-parse", signed["ref"].as_str().unwrap()],
        );
        let bytes = run_git(
            &world.bare,
            &[],
            &["show", &format!("{commit}:decision.json")],
        );
        assert!(bytes.contains(r#","downgrade":true,"nonce""#), "{bytes}");
        let installed = model.one(Call::send("status"));
        assert_eq!(outcomes(&installed), ["applied"], "{installed}");
        assert_eq!(
            installed["remoteDecisions"][0]["install"]["version"], "adlc-next 0.0.1",
            "{installed}"
        );
        assert_eq!(
            std::fs::read(&bed.installed).unwrap(),
            old_binary().as_bytes()
        );
    }

    #[test]
    fn the_owner_update_command_needs_a_terminal_a_target_and_a_release_tag() {
        let output = adlc_conformance::core::clean_command(support::BIN)
            .args([
                "update",
                "--remote",
                "--run",
                OTHER_RUN,
                "--target",
                platform(),
                "v1.2.3",
            ])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            reply["refusal"]["code"], "person-remote-required",
            "{reply}"
        );
        for args in [
            vec!["update", "--remote", "--run", OTHER_RUN, "v1.2.3"],
            vec!["update", "--remote", "--target", platform(), "v1.2.3"],
            vec![
                "update",
                "--remote",
                "--run",
                OTHER_RUN,
                "--target",
                platform(),
            ],
            vec![
                "update",
                "--remote",
                "--run",
                OTHER_RUN,
                "--target",
                platform(),
                "v1",
                "v2",
            ],
            vec![
                "--session",
                "s",
                "update",
                "--remote",
                "--run",
                OTHER_RUN,
                "--target",
                platform(),
                "v1.2.3",
            ],
        ] {
            let output = adlc_conformance::core::clean_command(support::BIN)
                .args(&args)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(2), "{args:?}");
        }
    }
}

/// The decision file that the ref `reference` holds on origin.
fn decision_on_origin(world: &World, reference: &str) -> Value {
    let text = run_git(
        &world.bare,
        &[],
        &["cat-file", "blob", &format!("{reference}:decision.json")],
    );
    serde_json::from_str(&text).unwrap()
}

#[test]
fn the_owners_remote_approval_delegates_the_run_signer_by_default() {
    let Some(mut world) = World::new("remote-delegate") else {
        return;
    };
    // The agent's committer email, a@example.org, is outside this domain. The base does
    // not name signing.delegatedSigners: delegated run signers are on by default.
    world.signing = json!({"mode":"git","emailDomain":"example.com"});
    let (mut model, run) = world.run_at_approval("remote-delegate");
    let packet = model.one(Call::send("next"));
    let elsewhere = &packet["approveElsewhere"];
    // The command does not change: the owner needs no extra flag.
    assert_eq!(
        elsewhere["approve"],
        format!("adlc-next approve --remote feature --run {run}"),
        "{packet}"
    );
    let signer = elsewhere["signer"].as_str().unwrap_or_default().to_string();
    assert!(adlc_evidence::valid_signer_key(&signer), "{packet}");
    // Origin holds the public key, and only that.
    let published = run_git(
        &world.bare,
        &[],
        &[
            "cat-file",
            "blob",
            &format!("refs/adlc/signer/{run}:signer.pub"),
        ],
    );
    assert_eq!(published, signer);

    let clone = world.owner_clone("delegate");
    let key = world.owner_key.to_str().unwrap();
    let signed = world.owner(
        &clone,
        &[
            "approve", "--remote", "feature", "--run", &run, "--key", key,
        ],
        "approve",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    let decision = decision_on_origin(&world, signed["ref"].as_str().unwrap());
    assert_eq!(decision["signer"], signer, "{decision}");
    let issued = adlc_signals::remote::seconds(decision["issued"].as_str().unwrap()).unwrap();
    let until = adlc_signals::remote::seconds(decision["signerExpires"].as_str().unwrap()).unwrap();
    assert_eq!(until - issued, 7 * 24 * 60 * 60, "{decision}");

    // A listed key delegates another key than the run's: ADLC signs nothing for it.
    let other = std::fs::read_to_string(world.agent_key.with_extension("pub")).unwrap();
    let other = other.trim().rsplit_once(' ').unwrap().0.to_string();
    let mut wrong = decision.clone();
    wrong["signer"] = json!(other);
    wrong["nonce"] = json!("33333333333333333333333333333333");
    // The newest name is checked first.
    world.push_signed(&run, &world.owner_key, &wrong, "20991231T235959Z");
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["remote-signer", "applied"], "{reply}");

    // The run key signed the approval, not the git signer.
    let (commit, statement) = approval(&model.repo, &run).unwrap();
    assert!(adlc_evidence::signed_by(&model.repo, &commit, &signer));
    assert!(!adlc_evidence::signed_by(&model.repo, &commit, &other));
    let message = run_git(&model.repo, &[], &["log", "-1", "--format=%B", &commit]);
    assert!(message.contains("Adlc-Signer: run-key"), "{message}");
    assert_eq!(
        adlc_evidence::approval_source(&model.repo, &commit).unwrap(),
        Some(adlc_evidence::ApprovalSource::Remote)
    );
    assert_eq!(
        statement["predicate"]["evidence"].as_array().unwrap().len(),
        4,
        "{statement}"
    );
}

#[test]
fn in_unsigned_mode_no_run_key_exists_and_the_approval_delegates_nothing() {
    let Some(mut world) = World::new("remote-no-delegate") else {
        return;
    };
    world.signing = json!({"mode":"unsigned","emailDomain":"example.com"});
    let (mut model, run) = world.run_at_approval("remote-no-delegate");
    let packet = model.one(Call::send("next"));
    assert!(
        packet["approveElsewhere"].get("signer").is_none(),
        "{packet}"
    );
    let listed = run_git(&world.bare, &[], &["for-each-ref", "refs/adlc/signer"]);
    assert_eq!(listed, "");
    let clone = world.owner_clone("no-delegate");
    let key = world.owner_key.to_str().unwrap();
    let signed = world.owner(
        &clone,
        &[
            "approve", "--remote", "feature", "--run", &run, "--key", key,
        ],
        "approve",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    let decision = decision_on_origin(&world, signed["ref"].as_str().unwrap());
    assert!(decision.get("signer").is_none(), "{decision}");
    assert!(decision.get("signerExpires").is_none(), "{decision}");
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
}

#[test]
fn where_the_base_turns_delegated_signers_off_no_run_key_exists_and_nothing_is_delegated() {
    let Some(mut world) = World::new("remote-delegate-off") else {
        return;
    };
    world.signing = json!({"mode":"git","emailDomain":"example.com","delegatedSigners":"off"});
    let (mut model, run) = world.run_at_approval("remote-delegate-off");
    let packet = model.one(Call::send("next"));
    assert!(
        packet["approveElsewhere"].get("signer").is_none(),
        "{packet}"
    );
    let listed = run_git(&world.bare, &[], &["for-each-ref", "refs/adlc/signer"]);
    assert_eq!(listed, "");
    let clone = world.owner_clone("delegate-off");
    let key = world.owner_key.to_str().unwrap();
    let signed = world.owner(
        &clone,
        &[
            "approve", "--remote", "feature", "--run", &run, "--key", key,
        ],
        "approve",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    let decision = decision_on_origin(&world, signed["ref"].as_str().unwrap());
    assert!(decision.get("signer").is_none(), "{decision}");
    assert!(decision.get("signerExpires").is_none(), "{decision}");
}

#[test]
fn the_core_publishes_the_run_key_at_start_and_the_owner_delegates_it() {
    let Some(mut world) = World::new("remote-delegate-start") else {
        return;
    };
    // The agent's committer email, a@example.org, is outside this domain.
    world.signing = json!({"mode":"git","emailDomain":"example.com"});
    let (model, run, reply) =
        world.started_reply_on(Model::builtin("remote-delegate-start"), json!({}));
    // The run key exists before the run's first statement, and origin holds its public half.
    let elsewhere = &reply["delegateElsewhere"];
    assert_eq!(
        elsewhere["command"],
        format!("adlc-next delegate --remote --run {run}"),
        "{reply}"
    );
    let signer = elsewhere["signer"].as_str().unwrap_or_default().to_string();
    assert!(adlc_evidence::valid_signer_key(&signer), "{reply}");
    assert!(
        reply["notice"]
            .as_str()
            .unwrap_or_default()
            .contains(&format!("adlc-next delegate --remote --run {run}")),
        "{reply}"
    );
    assert!(
        adlc_evidence::read_chain(&model.repo, &run)
            .unwrap()
            .is_empty()
    );
    let published = run_git(
        &world.bare,
        &[],
        &[
            "cat-file",
            "blob",
            &format!("refs/adlc/signer/{run}:signer.pub"),
        ],
    );
    assert_eq!(published, signer);

    // The owner signs the delegation in their own clone.
    let clone = world.owner_clone("delegate-start");
    let key = world.owner_key.to_str().unwrap();
    let signed = world.owner(
        &clone,
        &["delegate", "--remote", "--run", &run, "--key", key],
        "delegate",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(signed["action"], "delegate", "{signed}");
    let decision = decision_on_origin(&world, signed["ref"].as_str().unwrap());
    assert_eq!(decision["action"], "delegate", "{decision}");
    assert_eq!(decision["question"], "delegate", "{decision}");
    assert_eq!(decision["signer"], signer, "{decision}");
    assert!(decision.get("plan").is_none(), "{decision}");
    let seconds =
        |name: &str| adlc_signals::remote::seconds(decision[name].as_str().unwrap()).unwrap();
    let week = 7 * 24 * 60 * 60;
    assert_eq!(
        seconds("signerExpires") - seconds("issued"),
        week,
        "{decision}"
    );
    assert_eq!(seconds("expires") - seconds("issued"), week, "{decision}");
}

#[test]
fn the_core_checks_that_a_delegation_names_the_run_key() {
    let Some(mut world) = World::new("remote-delegate-check") else {
        return;
    };
    world.signing = json!({"mode":"git","emailDomain":"example.com"});
    // A run that waits for the owner, so ADLC reads its decisions.
    let (mut model, run) = world.run_at_approval("remote-delegate-check");
    let clone = world.owner_clone("delegate-check");
    let key = world.owner_key.to_str().unwrap();
    let signed = world.owner(
        &clone,
        &["delegate", "--remote", "--run", &run, "--key", key],
        "delegate",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    let decision = decision_on_origin(&world, signed["ref"].as_str().unwrap());
    // A listed key delegates another key than the run's.
    let other = std::fs::read_to_string(world.agent_key.with_extension("pub")).unwrap();
    let other = other.trim().rsplit_once(' ').unwrap().0.to_string();
    let mut wrong = decision.clone();
    wrong["signer"] = json!(other);
    wrong["nonce"] = json!("44444444444444444444444444444444");
    // The newest name is checked first.
    world.push_signed(&run, &world.owner_key, &wrong, "20991231T235959Z");
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["remote-signer", "applied"], "{reply}");
    // A delegation approves no plan: the run still waits for the owner's approval.
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    assert_eq!(reply["waitingFor"], "owner", "{reply}");
}

#[test]
fn where_the_base_turns_delegated_signers_off_the_owner_cannot_delegate() {
    let Some(mut world) = World::new("remote-delegate-start-off") else {
        return;
    };
    world.signing = json!({"mode":"git","emailDomain":"example.com","delegatedSigners":"off"});
    let (_model, run, reply) =
        world.started_reply_on(Model::builtin("remote-delegate-start-off"), json!({}));
    assert!(reply.get("delegateElsewhere").is_none(), "{reply}");
    let listed = run_git(&world.bare, &[], &["for-each-ref", "refs/adlc/signer"]);
    assert_eq!(listed, "");
    let clone = world.owner_clone("delegate-start-off");
    let key = world.owner_key.to_str().unwrap();
    let refused = world.owner(
        &clone,
        &["delegate", "--remote", "--run", &run, "--key", key],
        "delegate",
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("signing.delegatedSigners to off"),
        "{refused}"
    );
    let decisions = run_git(&world.bare, &[], &["for-each-ref", "refs/adlc/remote"]);
    assert_eq!(decisions, "");
}

/// Writes the note of each step of the `stubs` table and calls done, so ADLC writes
/// the closing statement. Returns the evidence names of that statement.
fn close_stubs(model: &mut Model, run: &str) -> Vec<String> {
    let mut last = Value::Null;
    for step in ["stub-one", "stub-two", "stub-three"] {
        model.replay(vec![Call::write(
            support::model::note_path(run, step),
            "finished\n",
        )]);
        last = model.one(Call::send("done"));
        assert_eq!(last["ok"], true, "{last}");
    }
    assert!(last["step"].is_null(), "{last}");
    let (_, bytes) = adlc_evidence::read_chain(&model.repo, run)
        .unwrap()
        .pop()
        .expect("a closing statement");
    let st: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(st["predicate"]["step"], "minimal", "{st}");
    st["predicate"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap().to_string())
        .collect()
}

/// A normal run under a launch grant closes with its `run-grant` evidence (contract §9.2),
/// so the gate can check the grant.
#[test]
fn a_granted_run_records_its_grant_in_the_closing_statement() {
    let Some(world) = World::new("close-granted") else {
        return;
    };
    let grant = world.dir.path.join("grant.json");
    std::fs::write(
        &grant,
        json!({"schema":"adlc.grant/1","repository":"acme/app",
            "scope":["planApproval.sensitive-code"],"expires":"2999-01-01T00:00:00Z"})
        .to_string(),
    )
    .unwrap();
    let signed = std::process::Command::new("ssh-keygen")
        .args([
            "-q",
            "-Y",
            "sign",
            "-n",
            adlc_evidence::GRANT_NAMESPACE,
            "-f",
        ])
        .arg(&world.owner_key)
        .arg(&grant)
        .status()
        .unwrap();
    assert!(signed.success());
    let (mut model, run, reply) = world.started_reply_with(
        Model::new("close-granted"),
        json!({"planApproval.sensitive-code":"grant"}),
        vec![("ADLC_NEXT_GRANT", grant.to_str().unwrap().to_string())],
    );
    let status = model.one(Call::send("status"));
    assert!(status["grant"]["id"].is_string(), "{reply}\n{status}");
    let names = close_stubs(&mut model, &run);
    assert!(names.iter().any(|name| name == "run-grant"), "{names:?}");
    assert!(
        !names
            .iter()
            .any(|name| name == adlc_evidence::SIGNER_DELEGATIONS_EVIDENCE),
        "{names:?}"
    );
}

/// A normal run under the owner's delegate decision closes with its `signer-delegations`
/// evidence (contract §9.3), so the gate can check the delegation.
#[test]
fn a_delegated_run_records_its_delegation_in_the_closing_statement() {
    let Some(mut world) = World::new("close-delegated") else {
        return;
    };
    // The agent's committer email, a@example.org, is outside this domain: the run key signs.
    world.signing = json!({"mode":"git","emailDomain":"example.com"});
    let (mut model, run, reply) = world.started_reply_on(Model::new("close-delegated"), json!({}));
    assert!(reply["delegateElsewhere"]["signer"].is_string(), "{reply}");
    let clone = world.owner_clone("close-delegated");
    let key = world.owner_key.to_str().unwrap();
    let signed = world.owner(
        &clone,
        &["delegate", "--remote", "--run", &run, "--key", key],
        "delegate",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    let names = close_stubs(&mut model, &run);
    assert!(
        names
            .iter()
            .any(|name| name == adlc_evidence::SIGNER_DELEGATIONS_EVIDENCE),
        "{names:?}"
    );
    assert!(!names.iter().any(|name| name == "run-grant"), "{names:?}");
}

/// The owner countersigns the closing statement that origin holds (contract §10, "Owner
/// countersignature"). The decision goes to the ref that the gate reads for that exact
/// commit. The run never acts on a countersignature, wherever its ref is.
#[test]
fn the_owner_countersigns_the_closing_statement_and_the_run_does_not_act_on_it() {
    let Some(world) = World::new("countersign") else {
        return;
    };
    let (mut model, run, _) = world.started_reply_on(Model::new("countersign"), json!({}));
    let clone = world.owner_clone("countersign");
    let key = world.owner_key.to_str().unwrap();
    let args = ["countersign", "--remote", "--run", &run, "--key", key];
    // A run without a certificate on origin has nothing to countersign.
    let refused = world.owner(&clone, &args, "countersign");
    assert_eq!(refused["ok"], false, "{refused}");
    let listed = run_git(&world.bare, &[], &["for-each-ref", "refs/adlc/countersign"]);
    assert_eq!(listed, "");

    close_stubs(&mut model, &run);
    let tip = run_git(
        &model.repo,
        &[],
        &["rev-parse", &format!("refs/adlc/cert/{run}")],
    );
    run_git(
        &model.repo,
        &[],
        &[
            "push",
            "-q",
            world.bare.to_str().unwrap(),
            &format!("refs/adlc/cert/{run}:refs/adlc/cert/{run}"),
        ],
    );
    let signed = world.owner(&clone, &args, "countersign");
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(signed["action"], "countersign", "{signed}");
    let reference = format!("refs/adlc/countersign/{run}/{tip}");
    assert_eq!(signed["ref"], reference, "{signed}");
    let decision = decision_on_origin(&world, &reference);
    assert_eq!(decision["action"], "countersign", "{decision}");
    assert_eq!(decision["commit"], tip, "{decision}");
    assert_eq!(
        decision["question"],
        format!("countersign-{}", &tip[..12]),
        "{decision}"
    );
    assert!(decision.get("plan").is_none(), "{decision}");
    assert!(decision.get("signer").is_none(), "{decision}");
    let seconds =
        |name: &str| adlc_signals::remote::seconds(decision[name].as_str().unwrap()).unwrap();
    assert_eq!(
        seconds("expires") - seconds("issued"),
        7 * 24 * 60 * 60,
        "{decision}"
    );
    // A second signature for the same closing statement replaces the first one.
    let again = world.owner(&clone, &args, "countersign");
    assert_eq!(again["ok"], true, "{again}");
    assert_ne!(again["commit"], signed["commit"], "{again}");
    let on_origin = run_git(&world.bare, &[], &["rev-parse", &reference]);
    assert_eq!(on_origin, again["commit"].as_str().unwrap());

    // An agent with push rights puts the countersignature among the run's decisions. The
    // run refuses it and changes nothing.
    let bytes = run_git(
        &world.bare,
        &[],
        &["cat-file", "blob", &format!("{reference}:decision.json")],
    );
    let signature = run_git(
        &world.bare,
        &[],
        &[
            "cat-file",
            "blob",
            &format!("{reference}:decision.json.sig"),
        ],
    );
    let bytes = format!("{bytes}\n");
    let id = adlc_signals::remote::id(bytes.as_bytes());
    world.push_files(
        &run,
        &format!("20991231T235959Z-{id}"),
        bytes.as_bytes(),
        format!("{signature}\n").as_bytes(),
    );
    let before = adlc_evidence::read_chain(&model.repo, &run).unwrap().len();
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["remote-action"], "{reply}");
    assert_eq!(
        adlc_evidence::read_chain(&model.repo, &run).unwrap().len(),
        before
    );
}

#[test]
fn the_owner_signs_a_re_pin_of_a_new_proxy_port_from_another_clone() {
    let Some(world) = World::new("remote-repin") else {
        return;
    };
    let env = |port: &str| {
        vec![
            ("GIT_SSH_COMMAND", world.ssh.clone()),
            ("GIT_CONFIG_GLOBAL", "/dev/null".to_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
            ("GIT_CONFIG_COUNT", "0".to_string()),
            (adlc::routes::TEST_PIN_ENV, "1".to_string()),
            ("HTTPS_PROXY", format!("http://127.0.0.1:{port}")),
        ]
    };
    let (model, run, _) = world.started_reply_with(
        Model::builtin("remote-repin"),
        json!({}),
        vec![
            (adlc::routes::TEST_PIN_ENV, "1".to_string()),
            ("HTTPS_PROXY", "http://127.0.0.1:9".to_string()),
        ],
    );
    // The platform moves the proxy port, so the agent's calls refuse.
    let mut model = model.with_env(env("10"));
    let refused = model.one(Call::send("next"));
    assert_eq!(refused["refusal"]["code"], "route-changed", "{refused}");
    let next = refused["refusal"]["next"].as_str().unwrap();
    let at = next.find("--routes ").expect("the remote re-pin command") + "--routes ".len();
    let digest = next[at..at + 71].to_string();
    assert!(digest.starts_with("sha256:"), "{next}");

    // A decision that the agent's key signs is refused.
    let question =
        adlc_signals::remote::repin_question(&digest).unwrap_or_else(|| panic!("{digest} {next}"));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let forged = json!({"schema":"adlc.remote/1","repository":"acme/app","run":run,
        "action":"repin","question":question,"routes":digest,
        "addresses":["HTTPS_PROXY=http://127.0.0.1:10"],
        "nonce":"44444444444444444444444444444444",
        "issued":adlc_evidence::timestamp_at(now - 60),
        "expires":adlc_evidence::timestamp_at(now + 3600)});
    world.push_signed(&run, &world.agent_key, &forged, "20260101T000004Z");
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["remote-key"], "{reply}");
    let reply = model.one(Call::send("next"));
    assert_eq!(reply["refusal"]["code"], "route-changed", "{reply}");

    // The owner signs the re-pin from their own clone; the run reads it and moves its pin.
    let clone = world.owner_clone("repin");
    let key = world.owner_key.to_str().unwrap();
    // A signed address that is not the offered one moves nothing.
    let wrong = world.owner(
        &clone,
        &[
            "repin",
            "--remote",
            "--run",
            &run,
            "--routes",
            &digest,
            "--address",
            "HTTPS_PROXY=http://127.0.0.1:11",
            "--key",
            key,
        ],
        "repin",
    );
    assert_eq!(wrong["ok"], true, "{wrong}");
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["repin-address"], "{reply}");
    assert!(
        next.contains("--address HTTPS_PROXY=http://127.0.0.1:10"),
        "{next}"
    );
    let signed = world.owner(
        &clone,
        &[
            "repin",
            "--remote",
            "--run",
            &run,
            "--routes",
            &digest,
            "--address",
            "HTTPS_PROXY=http://127.0.0.1:10",
            "--key",
            key,
        ],
        "repin",
    );
    assert_eq!(signed["ok"], true, "{signed}");
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["applied"], "{reply}");
    let reply = model.one(Call::send("next"));
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
    assert!(model.log(&run).iter().any(|event| {
        event["event"] == "route-repin"
            && event["route"] == "remote"
            && event["decision"] == signed["decision"]
    }));

    // A second change refuses again: the signed re-pin covered only the first one.
    let mut model = model.with_env(env("11"));
    let reply = model.one(Call::send("next"));
    assert_eq!(reply["refusal"]["code"], "route-changed", "{reply}");
    assert!(
        !reply["refusal"]["next"].as_str().unwrap().contains(&digest),
        "{reply}"
    );

    // One decision applies once: the same decision under a newer ref name is a replay.
    let name = signed["ref"].as_str().unwrap().rsplit('/').next().unwrap();
    let commit = run_git(
        &world.bare,
        &[],
        &["rev-parse", &format!("refs/adlc/remote/{run}/{name}")],
    );
    let id = signed["decision"].as_str().unwrap();
    run_git(
        &world.bare,
        &[],
        &[
            "update-ref",
            &format!("refs/adlc/remote/{run}/29990101T000000Z-{id}"),
            &commit,
        ],
    );
    let reply = model.one(Call::send("status"));
    assert_eq!(outcomes(&reply), ["remote-used"], "{reply}");
    let reply = model.one(Call::send("next"));
    assert_eq!(reply["refusal"]["code"], "route-changed", "{reply}");
    let repins = model
        .log(&run)
        .iter()
        .filter(|event| event["event"] == "route-repin")
        .count();
    assert_eq!(repins, 1);
}
