//! Remote decisions: the owner approves, stops or archives a run from another clone
//! (contract §7.1, "Act on a run from another machine", and §7.2, "Remote decisions").
//!
//! Origin is `ssh://git@github.com/acme/app.git`, so the run binds to `acme/app`. A
//! synthetic `ssh` program serves it from a local bare repository. The owner's command
//! runs in a pseudo-terminal from `script`. Keys are made at run time; none is committed.
mod support;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use support::model::{Call, Model};

const SPEC: &str = include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md");
const TICKET: &str = include_str!("../../adlc-ticket/tests/fixtures/tickets/good/basic.json");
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
    let output = isolated(&mut std::process::Command::new("git"))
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
    let mut child = isolated(&mut std::process::Command::new("git"))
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
}

impl World {
    /// `None` without ssh-keygen or script outside CI.
    fn new(label: &str) -> Option<Self> {
        let dir = adlc_conformance::target_scratch!(&format!("{label}-world"));
        let key = |name: &str| -> Option<(PathBuf, String)> {
            let key = dir.path.join(name);
            let made = std::process::Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "synthetic", "-f"])
                .arg(&key)
                .status();
            match made {
                Ok(status) if status.success() => {}
                _ if std::env::var_os("CI").is_none() => return None,
                other => panic!("Install ssh-keygen to run the remote decision tests: {other:?}"),
            }
            let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
            Some((key, public.trim().to_string()))
        };
        let script = std::process::Command::new("script")
            .arg("--version")
            .output();
        if !script.is_ok_and(|output| output.status.success()) {
            assert!(
                std::env::var_os("CI").is_none(),
                "Install script (util-linux) to run the remote decision tests"
            );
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
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\nfor last; do :; done\ncase \"$last\" in\n  git-upload-pack*) exec git-upload-pack '{0}' ;;\n  git-receive-pack*) exec git-receive-pack '{0}' ;;\nesac\nexit 1\n",
                bare.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let ssh = ssh.to_str().unwrap().to_string();
        Some(Self {
            dir,
            owner_key,
            agent_key,
            owner_public,
            bare,
            ssh,
        })
    }

    fn env(&self) -> [(&str, &str); 1] {
        [("GIT_SSH_COMMAND", self.ssh.as_str())]
    }

    /// A run on branch `feature` that waits for the owner's plan approval.
    fn run_at_approval(&self, label: &str) -> (Model, String) {
        let mut model = Model::builtin(label).with_env(vec![
            ("GIT_SSH_COMMAND", self.ssh.clone()),
            ("GIT_CONFIG_GLOBAL", "/dev/null".into()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_COUNT", "0".into()),
        ]);
        let repo = model.repo.clone();
        let env = self.env();
        run_git(&repo, &[], &["remote", "add", "origin", ORIGIN]);
        let config = json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},
            "humanGates":{"level":"standard","grantKeys":[self.owner_public]}});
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
        let mut ticket: Value = serde_json::from_str(TICKET).unwrap();
        ticket["id"] = json!(run);
        ticket["decisions"] = json!([]);
        ticket["signals"] = json!([
            {"id":"unclear-request","from":"request","reason":"Synthetic signal"},
            {"id":"sensitive-code","from":"request","reason":"Synthetic signal"}
        ]);
        model.replay(vec![
            Call::write(format!(".adlc/changes/{run}/ticket.json"), ticket.to_string()),
            Call::write(format!(".adlc/changes/{run}/spec.md"), SPEC),
            Call::write(
                format!(".adlc/changes/{run}/questions.json"),
                r#"[{"id":"D1","text":"Which format?","options":[],"recommended":"CSV","reason":"Keeps rows portable."}]"#,
            ),
        ]);
        model.one(Call::send("done"));
        ticket["decisions"] = json!([{"id":"D1","question":"Which format?","answer":"CSV","by":"policy","noChange":true}]);
        let path = repo.join(format!(".adlc/changes/{run}/ticket.json"));
        let mut current: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        current["decisions"][0]["noChange"] = json!(true);
        model.replay(vec![Call::write(
            format!(".adlc/changes/{run}/ticket.json"),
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
        let mut line = shell_quote(support::BIN);
        for arg in args {
            line.push(' ');
            line.push_str(&shell_quote(arg));
        }
        use std::io::Write;
        let mut child = isolated(&mut std::process::Command::new("script"))
            .args(["-q", "-e", "-c", &line, "/dev/null"])
            .current_dir(clone)
            .env("GIT_SSH_COMMAND", &self.ssh)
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
        run_git(
            bare,
            &[],
            &[
                "update-ref",
                &format!("refs/adlc/remote/{run}/{name}"),
                &commit,
            ],
        );
    }
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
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
    let packet = model.one(Call::send("next"));
    let elsewhere = &packet["approveElsewhere"];
    assert_eq!(
        elsewhere["approve"],
        format!("adlc-next approve --remote feature --run {run}"),
        "{packet}"
    );
    assert_eq!(elsewhere["branchPushed"], true, "{packet}");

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
    let spec = model.repo.join(format!(".adlc/changes/{run}/spec.md"));
    let changed = std::fs::read_to_string(&spec).unwrap().replacen(
        "Keep exported rows readable.",
        "Keep exported rows and headers readable.",
        1,
    );
    std::fs::write(&spec, changed).unwrap();
    run_git(
        &model.repo,
        &[],
        &["commit", "-q", "--no-gpg-sign", "-am", "Plan files"],
    );
    let reply = model.one(Call::send("next"));
    assert_eq!(outcomes(&reply), ["remote-plan"], "{reply}");
    assert!(approval(&model.repo, &run).is_none());

    // The owner reads the changed plan and signs again.
    let packet = model.one(Call::send("next"));
    assert_eq!(packet["approveElsewhere"]["branchPushed"], true, "{packet}");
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
    // As after a terminal approval, the agent calls done next.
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
    let reply = model.one(Call::send("done"));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_ne!(reply["step"], "plan-approval", "{reply}");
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
    let output = std::process::Command::new(support::BIN)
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
    let output = std::process::Command::new(support::BIN)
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
        let output = std::process::Command::new(support::BIN)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}
