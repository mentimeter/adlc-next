use crate::fixture as signing_fixture;
use crate::gate_server;
use crate::support;
use adlc_conformance::core::{HarnessJudge, Serve};
use adlc_conformance::model_stub::{Response, Stub};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Run {
    /// The `serve` process that answers `start` and `done`. The core looks up the repository
    /// and the run again for each request, so one process serves every call that has the same
    /// folder and environment. It is the first field, so it stops before its folder goes.
    serve: std::cell::RefCell<Option<Served>>,
    repo: PathBuf,
    stub: Stub,
    /// The harness judge subagent: `start` and `done` answer its dispatches from this queue.
    judge: std::cell::RefCell<HarnessJudge>,
    /// More environment for `start` and `done`.
    env: Vec<(&'static str, String)>,
    key: String,
    table: &'static str,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}

/// A running `serve` and the folder and environment that it started with.
struct Served {
    folder: PathBuf,
    env: Vec<(String, String)>,
    serve: Serve,
}

#[test]
fn retroactive_signal_and_base_proof_have_explanations() {
    if signing_fixture::isolated("signals::retroactive_signal_and_base_proof_have_explanations") {
        return;
    }
    let run = Run::new("retroactive-explanations");
    let started = run.call(&["start", "Update docs"]);
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(
        started["sizeNotices"],
        json!([
            "🚦 **This run is quick:** no plan step. The agent makes the change, then the checks run."
        ]),
        "{started}"
    );
    // The first packet of a quick run never speaks of the plan while it says there is none.
    assert_eq!(
        started["phaseIntro"], "**P4 Build:** making the change, then running automated checks.",
        "{started}"
    );
    let first = format!("{} {}", started["phaseIntro"], started["sizeNotices"]);
    assert!(
        !(first.contains("the plan") && first.contains("no plan")),
        "{first}"
    );
    let next = run.call(&["next"]);
    assert!(next.get("sizeNotices").is_none(), "{next}");
    let signal = run.call(&["why", "retroactive"]);
    assert_eq!(signal["ok"], true, "{signal}");
    assert_eq!(signal["present"], false);
    assert!(
        signal["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["step"] == "base-proof")
    );
    let step = run.call(&["why", "base-proof"]);
    assert_eq!(step["ok"], true, "{step}");
    assert_eq!(step["step"], "base-proof");
    assert!(step["why"].as_str().is_some_and(|s| !s.is_empty()));
}
impl Run {
    fn default_answer() -> Value {
        json!({"verdicts": [
            {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
            {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
        ]})
    }
    fn new(label: &str) -> Self {
        Self::with_judge(label, Self::default_answer())
    }
    /// A run in a new scratch folder named after `label` with `README.md` holding "Base docs"
    /// committed. The test binary builds the repository once, into a template, and each call
    /// copies it.
    fn with_readme(label: &str) -> Self {
        let answer = Self::default_answer();
        let (run, _) = Self::prepared(
            "base-readme",
            label,
            "signals-fixture",
            vec![answer.clone()],
            || {
                let run = Self::with_judge("signals-readme-template", answer);
                std::fs::write(run.repo.join("README.md"), "Base docs\n").unwrap();
                run.commit_all();
                (run, Value::Null)
            },
        );
        run
    }
    /// A run in a new scratch folder named after `label`. The test binary builds the empty
    /// repository once, into a template, and each call copies it.
    fn with_judge(label: &str, answer: Value) -> Self {
        let (run, _) = Self::prepared(
            "base",
            label,
            "signals-fixture",
            vec![answer.clone()],
            || (Self::fresh(label, answer), Value::Null),
        );
        run
    }
    /// Builds a new run in a folder named after `label`. Only [`Run::with_judge`] and a build
    /// of a template call it directly; other tests copy a template.
    fn fresh(label: &str, answer: Value) -> Self {
        let stub = Stub::start(vec![]);
        let scratch = support::scratch_repo(label);
        let repo = scratch.path.clone();
        support::signing::signal_repo(&repo);
        let status = adlc_conformance::test_env::git()
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "Initial fixture",
            ])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(status.status.success());
        Self {
            serve: std::cell::RefCell::new(None),
            repo,
            stub,
            judge: std::cell::RefCell::new(HarnessJudge::answering([answer])),
            env: vec![],
            key: ["test", "key"].join("-"),
            table: "signals-fixture",
            _scratch: scratch,
        }
    }
    /// A copy of the run that the test binary builds once with `build` into the template `name`,
    /// in a new scratch folder named after `label`, and the note that `build` returned. `name`
    /// must name every input of `build`.
    ///
    /// The run of `build` uses the step table `table` and queues the signal judge answers
    /// `answers`, and no other judge reply. A run of `build` with no key gives a copy with no
    /// key. The copy's judge answers with those that the build
    /// did not use. Outside Unix, each call builds its own run: the copies are proven on Unix
    /// only.
    fn prepared(
        name: &str,
        label: &str,
        table: &'static str,
        answers: Vec<Value>,
        build: impl FnOnce() -> (Run, Value),
    ) -> (Run, Value) {
        if cfg!(not(unix)) {
            return build();
        }
        let built = crate::template::modified(Path::new(support::BIN));
        let template = crate::template::prepared(&format!("signals-{name}-{built}"), |tree| {
            let (run, note) = build();
            assert_eq!(run.table, table);
            assert!(run.env.is_empty());
            assert!(run.key.is_empty() || run.key == ["test", "key"].join("-"));
            // Stop the builder's `serve` before the copy, so it writes nothing into the tree.
            run.serve.borrow_mut().take();
            let judge = run.judge.borrow();
            assert_eq!(judge.target_packets() + judge.decision_packets(), 0);
            crate::template::copy(&run.repo, tree);
            json!({
                "folder": run.repo.file_name().unwrap().to_str().unwrap(),
                "judged": judge.signal_packets(),
                "keyless": run.key.is_empty(),
                "note": note,
            })
            .to_string()
        });
        let note: Value = serde_json::from_str(&template.note).unwrap();
        let folder = note["folder"].as_str().unwrap();
        let scratch = adlc_conformance::target_scratch!(label);
        crate::template::copy(&template.path, &scratch.path);
        crate::template::relocate(&scratch.path, folder);
        // A packet in the note can name the old folder too.
        let name = scratch.path.file_name().unwrap().to_str().unwrap();
        let note: Value = serde_json::from_str(&template.note.replace(folder, name)).unwrap();
        let judged = note["judged"].as_u64().unwrap() as usize;
        let run = Self {
            serve: std::cell::RefCell::new(None),
            repo: scratch.path.clone(),
            stub: Stub::start(vec![]),
            judge: std::cell::RefCell::new(HarnessJudge::answering(
                answers.into_iter().skip(judged),
            )),
            env: vec![],
            key: if note["keyless"] == true {
                String::new()
            } else {
                ["test", "key"].join("-")
            },
            table,
            _scratch: scratch,
        };
        (run, note["note"].clone())
    }
    /// The folder of the template `name` of [`Run::prepared`], which a call built before.
    fn template(name: &str) -> PathBuf {
        let built = crate::template::modified(Path::new(support::BIN));
        crate::template::prepared(&format!("signals-{name}-{built}"), |_| {
            unreachable!("Run::prepared built the template {name}")
        })
        .path
    }
    fn call(&self, args: &[&str]) -> Value {
        self.call_with_path(args, None)
    }
    /// Call done, and once more when it opens premortem, which needs no agent work here.
    fn done_past_premortem(&self) -> Value {
        let reply = self.call(&["done"]);
        if reply["step"] == "premortem" {
            return self.call(&["done"]);
        }
        reply
    }
    fn call_with_path(&self, args: &[&str], path: Option<&std::ffi::OsStr>) -> Value {
        if args.first() == Some(&"answer") && args.get(2) == Some(&"approve") {
            let repo = adlc_core::git::discover(&self.repo).unwrap();
            let state =
                adlc_core::state::find_run(&repo.common_dir, repo.branch.as_deref().unwrap())
                    .unwrap();
            support::signing::approve_signal_plan(&self.repo, &state.run);
            // `plan-approval` stays open until the next `next` or `done`, so the test's own
            // `done` closes it. A `next` here would close it first (contract §7.1, "After the
            // approval is signed").
            return self.call(&["status"]);
        }
        if matches!(args.first(), Some(&"start" | &"done")) {
            return self.judged(args, path);
        }
        let mut command = support::command();
        if let Some(path) = path {
            command.env("PATH", path);
        }
        let out = command
            .args(args)
            .current_dir(&self.repo)
            .env("ADLC_NEXT_SESSION", "signals-test")
            .env("ADLC_NEXT_STEP_TABLE", self.table)
            .env("ADLC_AI_GATEWAY_URL", self.stub.url())
            .env("AI_GATEWAY_API_KEY", &self.key)
            .output()
            .unwrap();
        let reply = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        if args.first() == Some(&"done")
            && support::planning::commit_after_refusal(&self.repo, &reply)
        {
            return self.call(args);
        }
        reply
    }
    /// `start` or `done` through `serve`, so the harness judge can answer its dispatches.
    fn judged(&self, args: &[&str], path: Option<&std::ffi::OsStr>) -> Value {
        // The CLI calls of these tests run in the session `cli`.
        let mut request = json!({"id": args[0], "op": args[0], "session": "cli"});
        match args {
            ["start"] => {}
            ["start", text @ ..] => request["request"] = json!(text.join(" ")),
            ["done"] => {}
            ["done", "--step", step] => request["step"] = json!(step),
            // A blocker report, as the agent sends it through the harness tool.
            ["done", "--reason", reason] => request["reason"] = json!(reason),
            _ => panic!("unsupported call {args:?}"),
        }
        let url = self.stub.url();
        let path = path.map(|path| path.to_string_lossy().into_owned());
        let mut env = vec![
            ("ADLC_NEXT_STEP_TABLE", self.table),
            ("ADLC_AI_GATEWAY_URL", url.as_str()),
            ("AI_GATEWAY_API_KEY", self.key.as_str()),
        ];
        if let Some(path) = &path {
            env.push(("PATH", path.as_str()));
        }
        env.extend(self.env.iter().map(|(name, value)| (*name, value.as_str())));
        let settings = self.repo.join(".git/signals-settings.json");
        std::fs::write(
            &settings,
            // The person already chose notifications, so start asks no notification question.
            r#"{"pullRequest":{"hold":true},"worktree":{"mode":"off"},"notify":{"waiting":false}}"#,
        )
        .unwrap();
        let settings = settings.to_str().unwrap();
        env.push(("ADLC_NEXT_SETTINGS", settings));
        let mut served = self.serve.borrow_mut();
        let same = served.as_ref().is_some_and(|served| {
            served.folder == self.repo
                && served.env.len() == env.len()
                && served
                    .env
                    .iter()
                    .zip(&env)
                    .all(|((name, value), (other, text))| name == other && value == text)
        });
        if !same {
            // Stop the earlier process before the next one starts.
            *served = None;
            *served = Some(Served {
                folder: self.repo.clone(),
                env: env
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect(),
                serve: Serve::start_with_env(Path::new(support::BIN), &self.repo, &env).unwrap(),
            });
        }
        let serve = &mut served.as_mut().unwrap().serve;
        // A test that clears `key` runs with no judge at all: no provider and no harness judge.
        let mut reply = if self.key.is_empty() {
            serve
                .ask(&request.to_string(), std::time::Duration::from_secs(120))
                .unwrap()
        } else {
            self.judge
                .borrow_mut()
                .ask(serve, request, std::time::Duration::from_secs(120))
        };
        drop(served);
        // The CLI reply has no request id.
        if let Some(reply) = reply.as_object_mut() {
            reply.remove("id");
        }
        if args.first() == Some(&"done")
            && support::planning::commit_after_refusal(&self.repo, &reply)
        {
            return self.judged(args, None);
        }
        reply
    }
    fn saved(&self, id: &str) -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(
                self.repo
                    .join(format!(".git/adlc-next/runs/{id}/signals.json")),
            )
            .expect("start must persist signals"),
        )
        .unwrap()
    }
    fn chain(&self, id: &str) -> Vec<Value> {
        adlc_evidence::read_chain(&self.repo, id)
            .unwrap()
            .iter()
            .map(|(_, b)| serde_json::from_slice(b).unwrap())
            .collect()
    }
    fn configure_test_command(&self) {
        std::fs::create_dir(self.repo.join(".adlc")).unwrap();
        std::fs::write(
            self.repo.join(".adlc/config.json"),
            r#"{"test":{"command":"git status --short"}}"#,
        )
        .unwrap();
        self.commit_all();
    }
    fn commit_all(&self) {
        let status = signing_fixture::git(&self.repo, &["status", "--porcelain"]);
        if status.is_empty() {
            return;
        }
        signing_fixture::git(&self.repo, &["add", "."]);
        signing_fixture::git(
            &self.repo,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic step changes",
            ],
        );
        assert_eq!(
            signing_fixture::git(&self.repo, &["status", "--porcelain"]),
            ""
        );
    }
    fn finish(&self, packet: Value) {
        self.finish_with_packets(packet);
    }
    /// Finishes the run and returns every packet that the core sent.
    fn finish_with_packets(&self, mut packet: Value) -> Vec<Value> {
        let mut packets = vec![packet.clone()];
        let id = packet["run"].as_str().unwrap().to_owned();
        let id_folder = adlc_evidence::run_folder::name(&id, None);
        let dir = self.repo.join(format!(".adlc/changes/{id_folder}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(id);
        ticket["decisions"] = json!([]);
        ticket["signals"] = json!([]);
        for _ in 0..30 {
            if packet["step"].is_null() {
                return packets;
            }
            if packet["step"] == "plan" && !dir.join("ticket.json").exists() {
                std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
                std::fs::write(
                    dir.join("spec.md"),
                    include_str!("../../../adlc-ticket/tests/fixtures/specs/listed.md"),
                )
                .unwrap();
            }
            if let Some(q) = packet["questions"].as_array().and_then(|q| q.first()) {
                let id = q["id"].as_str().unwrap();
                let choice = if id.starts_with("not-run-") {
                    "continue"
                } else {
                    assert_ne!(
                        id, "settle-first",
                        "unchanged plan must not open a second approval or settle-first: {packet}"
                    );
                    "approve"
                };
                packet = self.call(&["answer", q["id"].as_str().unwrap(), choice]);
            } else {
                self.commit_all();
                packet = self.call(&["done"]);
            }
            assert_eq!(packet["ok"], true, "{packet}");
            packets.push(packet.clone());
        }
        panic!("run did not finish: {packet}");
    }
}

#[cfg(unix)]
#[test]
fn failed_start_refs_with_origin_are_removed_and_named() {
    if signing_fixture::isolated("signals::failed_start_refs_with_origin_are_removed_and_named") {
        return;
    }
    let r = Run::new("failed-start-refs-origin");
    let missing_remote = r.repo.join(".git/missing-remote.git");
    signing_fixture::git(
        &r.repo,
        &["remote", "add", "origin", missing_remote.to_str().unwrap()],
    );
    // A clone with origin takes its run base from a local ref of origin's branch.
    signing_fixture::git(&r.repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    r.judge
        .replace(HarnessJudge::answering([json!({"verdicts": json!([
            {"signal":"behavior-change","verdict":"add","reason":"behavior"},
            {"signal":"unclear-request","verdict":"none","reason":"clear"}
        ])})]));
    let reply = r.call(&["start", "Edit README.md"]);
    assert_eq!(reply["refusal"]["code"], "evidence", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("Origin may still hold this start's evidence refs: refs/adlc/cert/"),
        "{reply}"
    );
    assert_eq!(
        signing_fixture::git(
            &r.repo,
            &["for-each-ref", "--format=%(refname)", "refs/adlc"]
        ),
        "",
        "{reply}"
    );
}

#[cfg(unix)]
#[test]
fn failed_start_refs_without_origin_are_removed() {
    if signing_fixture::isolated("signals::failed_start_refs_without_origin_are_removed") {
        return;
    }
    let r = Run::new("failed-start-refs-local");
    // Evidence writes run no clone hooks, so a trusted git wrapper outside the
    // checkout makes the run's state path unwritable once the cert ref exists.
    let tools = adlc_conformance::fixture::Scratch::temp("adlc-failed-start-git");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tools, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let real = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    signing_fixture::write_executable(
        &tools.join("git"),
        &format!(
            concat!(
                "#!/bin/sh\n",
                "block() {{\n",
                "  run=${{1##*/}}\n",
                "  mkdir -p \".git/adlc-next/runs/$run/state.json\"\n",
                "  touch .git/ref-created\n",
                "}}\n",
                // The request's ref writer gets each update on its input.
                "case \" $* \" in\n",
                "  *\" update-ref --stdin \"*)\n",
                "    while IFS= read -r line; do\n",
                "      printf '%s\\n' \"$line\"\n",
                "      case \"$line\" in\n",
                "        \"update refs/adlc/cert/\"*) ref=${{line#update }}; block \"${{ref%% *}}\" ;;\n",
                "      esac\n",
                "    done | '{git}' \"$@\"\n",
                "    exit $?\n",
                "    ;;\n",
                "esac\n",
                "'{git}' \"$@\" || exit $?\n",
                "case \" $* \" in\n",
                "  *\" update-ref \"*) ;;\n",
                "  *) exit 0 ;;\n",
                "esac\n",
                "for arg in \"$@\"; do\n",
                "  case \"$arg\" in\n",
                "    refs/adlc/cert/*) block \"$arg\" ;;\n",
                "  esac\n",
                "done\n",
            ),
            git = real.trim()
        ),
        0o755,
    );
    let path = std::env::join_paths(
        std::iter::once(tools.path.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    r.judge
        .replace(HarnessJudge::answering([json!({"verdicts": json!([
            {"signal":"behavior-change","verdict":"add","reason":"behavior"},
            {"signal":"unclear-request","verdict":"none","reason":"clear"}
        ])})]));
    let reply = r.call_with_path(&["start", "Edit README.md"], Some(&path));
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        r.repo.join(".git/ref-created").exists(),
        "fixture must create an evidence ref: {reply}"
    );
    assert!(
        !reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Origin may still hold"),
        "{reply}"
    );
    assert_eq!(
        signing_fixture::git(
            &r.repo,
            &["for-each-ref", "--format=%(refname)", "refs/adlc"]
        ),
        "",
        "{reply}"
    );
}

#[test]
fn a_done_that_does_not_reach_publication_keeps_its_own_limit_with_origin() {
    if signing_fixture::isolated(
        "signals::a_done_that_does_not_reach_publication_keeps_its_own_limit_with_origin",
    ) {
        return;
    }
    // The work frame comes before the clean-tree check, so a dirty tree still gets it first.
    for (dirty, refusal) in [(false, "not-ready"), (true, "uncommitted-changes")] {
        let r = Run::new("signals-short-check-with-origin");
        assert_eq!(r.call(&["start", "Edit README.md"])["step"], "minimal");
        let remote = r.repo.join(".git/budget-remote.git");
        signing_fixture::git(&r.repo, &["init", "--bare", remote.to_str().unwrap()]);
        signing_fixture::git(
            &r.repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        if dirty {
            std::fs::write(r.repo.join("README.md"), "Uncommitted docs\n").unwrap();
        }
        let engine =
            adlc_core::engine::Engine::new(r.repo.clone(), adlc_core::steps::signals_fixture());
        let mut out = Vec::new();
        {
            adlc_core::serve::serve(
                &engine,
                &b"{\"id\":1,\"session\":\"signals-test\",\"op\":\"done\",\"replyBudget\":true}\n"
                    [..],
                &mut out,
            )
        }
        .unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(
            lines[0],
            json!({"id":1,"replyTimeoutMs":60000}),
            "{lines:?}"
        );
        assert_eq!(lines[1]["refusal"]["code"], refusal, "{lines:?}");
    }
}

#[test]
fn signal_start_refuses_dirty_work_before_creating_a_run() {
    if signing_fixture::isolated("signals::signal_start_refuses_dirty_work_before_creating_a_run") {
        return;
    }
    for table in ["builtin", "signals-fixture"] {
        let mut r = Run::with_readme("signals-dirty-start");
        r.table = table;
        std::fs::write(r.repo.join("README.md"), "Pre-start docs\n").unwrap();
        std::fs::write(r.repo.join("extra.md"), "Pre-start file\n").unwrap();
        let started = r.call(&["start", "Edit README.md"]);
        assert_eq!(
            started["refusal"]["code"], "uncommitted-changes",
            "{started}"
        );
        let message = started["refusal"]["message"].as_str().unwrap();
        assert!(
            message.starts_with("Cannot start with uncommitted changes: "),
            "{started}"
        );
        assert!(message.contains("README.md"), "{started}");
        assert!(message.contains("extra.md"), "{started}");
        assert_eq!(
            started["refusal"]["next"],
            adlc_core::retroactive::entry::DIRTY_NEXT
        );
        assert!(!r.repo.join(".git/adlc-next/runs").exists());
        assert!(r.stub.requests().is_empty());
    }
}

#[test]
fn signal_start_saves_a_pre_existing_ignore_file_and_later_checks_its_hidden_files() {
    if signing_fixture::isolated(
        "signals::signal_start_saves_a_pre_existing_ignore_file_and_later_checks_its_hidden_files",
    ) {
        return;
    }
    // A harness wrote a self-ignoring ignore file before the run (#509). Each row
    // names what happens to the edited hidden file before the last `done`: put back,
    // so the saved files raise no signal, or committed, so it raises its signal.
    for (row, commit) in [("restored", false), ("committed", true)] {
        let r = Run::with_readme("signals-ignore-baseline");
        std::fs::create_dir_all(r.repo.join(".opencode")).unwrap();
        std::fs::write(
            r.repo.join(".opencode/.gitignore"),
            "package.json\n.gitignore\n",
        )
        .unwrap();
        std::fs::write(r.repo.join(".opencode/package.json"), "{}\n").unwrap();
        let started = r.call(&["start", "Edit README.md"]);
        assert_eq!(started["ok"], true, "{row}: {started}");
        let id = started["run"].as_str().unwrap();
        let baseline = r
            .repo
            .join(format!(".git/adlc-next/runs/{id}/ignore-baseline.json"));
        assert!(baseline.is_file(), "{row}: {started}");
        std::fs::write(r.repo.join("README.md"), "Edited docs\n").unwrap();
        r.commit_all();
        std::fs::write(r.repo.join(".opencode/package.json"), "{\"edited\":true}\n").unwrap();
        let done = r.call(&["done"]);
        assert_eq!(
            done["refusal"]["code"], "uncommitted-changes",
            "{row}: {done}"
        );
        let message = done["refusal"]["message"].as_str().unwrap();
        assert!(message.contains(".opencode/package.json"), "{row}: {done}");
        assert!(!message.contains(".opencode/.gitignore"), "{row}: {done}");
        if commit {
            signing_fixture::git(&r.repo, &["add", "--force", ".opencode/package.json"]);
            signing_fixture::git(
                &r.repo,
                &["commit", "--quiet", "--no-gpg-sign", "-m", "Harness file"],
            );
        } else {
            std::fs::write(r.repo.join(".opencode/package.json"), "{}\n").unwrap();
        }
        let done = r.call(&["done"]);
        assert_eq!(done["ok"], true, "{row}: {done}");
        let saved = r.saved(id);
        let reasons: Vec<&str> = saved["signals"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|signal| signal["id"] == "trust-root-change")
            .map(|signal| signal["reason"].as_str().unwrap())
            .collect();
        if commit {
            assert!(
                reasons
                    .iter()
                    .any(|reason| reason.contains(".opencode/package.json")),
                "{row}: {saved}"
            );
            assert_ne!(done["step"], Value::Null, "{row}: {done}");
        } else {
            // The unchanged saved files raise nothing, so no step is added.
            assert_eq!(saved["signals"], json!([]), "{row}: {saved}");
            assert!(done["step"].is_null(), "{row}: {done}");
        }
        assert!(
            reasons
                .iter()
                .all(|reason| !reason.contains(".opencode/.gitignore")),
            "{row}: {saved}"
        );
    }
}

/// Whether any part of `path` holds a name that Windows cannot create.
fn has_windows_illegal_name(path: &str) -> bool {
    path.split('/').any(|part| {
        part.contains(['<', '>', ':', '"', '|', '?', '*'])
            || part.ends_with('.')
            || part.ends_with(' ')
    })
}

/// The local-exclude and new-ignore-file kinds of the start-ignore vectors need a
/// signal-driven table.
#[test]
fn signal_start_local_exclude_vectors() {
    if signing_fixture::isolated("signals::signal_start_local_exclude_vectors") {
        return;
    }
    let file = "planning/start-ignore.jsonl";
    let cases = adlc_conformance::vectors::load(file).unwrap();
    let mut ran = 0;
    let mut template = None;
    for case in cases.iter().filter(|case| {
        let kind = case.str("kind");
        kind.starts_with("local-") || kind.starts_with("tool-owned-") || kind == "ignore-file-new"
    }) {
        adlc_conformance::schema::check_vector(file, &case.value)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        if case.str("kind") == "ignore-file-new" {
            ran += 1;
            new_ignore_file_case(case);
            continue;
        }
        if case.str("kind").starts_with("tool-owned-") {
            ran += 1;
            tool_owned_case(case);
            continue;
        }
        if !cfg!(unix) && has_windows_illegal_name(case.str("before")) {
            eprintln!(
                "{}: skipped, Windows file names cannot hold these characters",
                case.at()
            );
            continue;
        }
        ran += 1;
        let r = Run::with_readme("signals-local-exclude");
        if cfg!(unix) && template.is_none() {
            let path = Run::template("base-readme");
            template = Some((crate::template::digest(&path), path));
        }
        std::fs::write(r.repo.join(".git/info/exclude"), case.str("initial")).unwrap();
        let before = r.repo.join(case.str("before"));
        let kind = case.str("kind");
        if kind.starts_with("local-nested-") {
            std::fs::create_dir_all(&before).unwrap();
            signing_fixture::git(&before, &["init", "--quiet"]);
            signing_fixture::git(&before, &["config", "user.name", "Test"]);
            signing_fixture::git(&before, &["config", "user.email", "test@example.invalid"]);
            std::fs::write(before.join("entry.txt"), "seed\n").unwrap();
            signing_fixture::git(&before, &["add", "entry.txt"]);
            signing_fixture::git(
                &before,
                &["commit", "--quiet", "--no-gpg-sign", "-m", "Seed"],
            );
        } else {
            std::fs::create_dir_all(before.parent().unwrap()).unwrap();
            std::fs::write(&before, "owner file\n").unwrap();
        }
        let expect = case.get("expect");
        let started = r.call(&["start", "Edit README.md"]);
        if matches!(
            kind,
            "local-run-file" | "local-nested-run-file" | "local-nested-unexcluded"
        ) {
            assert_eq!(started["refusal"]["code"], expect["code"], "{}", case.at());
            let message = started["refusal"]["message"].as_str().unwrap();
            assert!(
                message.contains(expect["messageIncludes"].as_str().unwrap()),
                "{}: {started}",
                case.at()
            );
            if let Some(next_includes) = expect.get("nextIncludes").and_then(Value::as_str) {
                let next = started["refusal"]["next"].as_str().unwrap();
                assert!(next.contains(next_includes), "{}: {started}", case.at());
            }
            assert!(
                !r.repo.join(".git/adlc-next/runs").exists(),
                "{}",
                case.at()
            );
            continue;
        }
        assert_eq!(started["ok"], true, "{}: {started}", case.at());
        if matches!(kind, "local-accept" | "local-nested-accept") {
            assert!(
                started["notice"]
                    .as_str()
                    .unwrap()
                    .contains(expect["noticeIncludes"].as_str().unwrap()),
                "{}: {started}",
                case.at()
            );
            if kind == "local-nested-accept" {
                let id = started["run"].as_str().unwrap();
                std::fs::write(r.repo.join("README.md"), "Edited docs\n").unwrap();
                r.commit_all();
                let done = r.call(&["done"]);
                assert_eq!(done["ok"], true, "{}: {done}", case.at());
                assert_eq!(r.saved(id)["signals"], json!([]), "{}", case.at());
            }
            continue;
        }
        std::fs::write(r.repo.join("README.md"), "Edited docs\n").unwrap();
        r.commit_all();
        if kind == "local-nested-changed" {
            std::fs::write(before.join("entry.txt"), "updated\n").unwrap();
            signing_fixture::git(&before, &["add", "entry.txt"]);
            signing_fixture::git(
                &before,
                &["commit", "--quiet", "--no-gpg-sign", "-m", "Update"],
            );
        } else {
            let after = r.repo.join(case.str("after"));
            std::fs::write(&after, "changed after start\n").unwrap();
        }
        let done = r.call(&["done"]);
        assert_eq!(
            done["refusal"]["code"],
            expect["code"],
            "{}: {done}",
            case.at()
        );
        let message = done["refusal"]["message"].as_str().unwrap();
        assert!(
            message.contains(expect["messageIncludes"].as_str().unwrap()),
            "{}: {done}",
            case.at()
        );
        if kind == "local-new" {
            assert!(
                !message.contains(case.str("before")),
                "{}: {done}",
                case.at()
            );
            std::fs::remove_file(r.repo.join(case.str("after"))).unwrap();
        } else if kind == "local-nested-changed" {
            signing_fixture::git(&before, &["reset", "--hard", "--quiet", "HEAD~1"]);
        } else {
            std::fs::write(r.repo.join(case.str("after")), "owner file\n").unwrap();
        }
        let done = r.call(&["done"]);
        assert_ne!(
            done["refusal"]["code"],
            "uncommitted-changes",
            "{}: {done}",
            case.at()
        );
    }
    assert_eq!(ran, if cfg!(unix) { 18 } else { 16 });
    if let Some((before, path)) = template {
        assert_eq!(crate::template::digest(&path), before);
    }
}

/// The path of `folder` under the repository `top`, with `/` separators.
fn folder_name(top: &std::path::Path, folder: &std::path::Path) -> String {
    folder
        .strip_prefix(top)
        .unwrap()
        .to_str()
        .unwrap()
        .replace('\\', "/")
}

/// The bytes of a vector's ignore file: its `content`, or a rule that ignores everything.
fn ignore_content(case: &adlc_conformance::vectors::Case) -> String {
    case.value
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("*\n")
        .to_owned()
}

/// A folder that a tool owns holds an untracked ignore file that ignores the whole folder,
/// and no tracked file. It never counts: when it appears after start, when its files change
/// after start, and the reply names it once. A tracked ignore file keeps the strict rule.
fn tool_owned_case(case: &adlc_conformance::vectors::Case) {
    let r = Run::with_readme("signals-tool-owned");
    let kind = case.str("kind");
    let expect = case.get("expect");
    let notice_includes = |reply: &Value| {
        let wanted = expect["noticeIncludes"].as_str().unwrap();
        assert!(
            reply["notice"]
                .as_str()
                .is_some_and(|notice| notice.contains(wanted)),
            "{}: {reply}",
            case.at()
        );
    };
    if kind != "tool-owned-new" {
        let ignore = r.repo.join(case.str("before"));
        std::fs::create_dir_all(ignore.parent().unwrap()).unwrap();
        std::fs::write(&ignore, ignore_content(case)).unwrap();
        std::fs::write(ignore.parent().unwrap().join("seed"), "seed\n").unwrap();
        if kind == "tool-owned-tracked" {
            signing_fixture::git(&r.repo, &["add", "--force", case.str("before")]);
            signing_fixture::git(
                &r.repo,
                &["commit", "--quiet", "--no-gpg-sign", "-m", "Tracked ignore"],
            );
        }
    }
    let started = r.call(&["start", "Edit README.md"]);
    assert_eq!(started["ok"], true, "{}: {started}", case.at());
    if kind == "tool-owned-before" {
        notice_includes(&started);
    }
    std::fs::write(r.repo.join("README.md"), "Edited docs\n").unwrap();
    r.commit_all();
    match kind {
        "tool-owned-new" => {
            let ignore = r.repo.join(case.str("after"));
            std::fs::create_dir_all(ignore.parent().unwrap()).unwrap();
            std::fs::write(&ignore, ignore_content(case)).unwrap();
            std::fs::write(ignore.parent().unwrap().join("h"), "synthetic hook\n").unwrap();
        }
        "tool-owned-before" => {
            let folder = r.repo.join(case.str("before"));
            let folder = folder.parent().unwrap();
            std::fs::write(folder.join("seed"), "changed\n").unwrap();
            let after = r.repo.join(case.str("after"));
            std::fs::create_dir_all(after.parent().unwrap()).unwrap();
            std::fs::write(after, "{}\n").unwrap();
        }
        _ => {
            let ignore = r.repo.join(case.str("before"));
            std::fs::write(&ignore, format!("{}# edited\n", ignore_content(case))).unwrap();
        }
    }
    let done = r.call(&["done"]);
    if kind == "tool-owned-tracked" {
        assert_eq!(
            done["refusal"]["code"],
            expect["code"],
            "{}: {done}",
            case.at()
        );
        assert!(
            done["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(expect["messageIncludes"].as_str().unwrap()),
            "{}: {done}",
            case.at()
        );
        return;
    }
    assert_eq!(done["ok"], true, "{}: {done}", case.at());
    if kind == "tool-owned-new" {
        notice_includes(&done);
    }
}

/// A tool writes a self-ignoring ignore file after start, as a hook manager does during a
/// package install. In a folder with a tracked file, it counts as a change, and the refusal
/// asks the owner. With an answer,
/// the owner accepts the files and a later file that they hide still counts. Without one, a
/// committed ignore rule for the folder clears the refusal.
fn new_ignore_file_case(case: &adlc_conformance::vectors::Case) {
    let r = Run::with_readme("signals-new-ignore-file");
    std::fs::write(r.repo.join(".git/info/exclude"), case.str("initial")).unwrap();
    let ignore = r.repo.join(case.str("after"));
    let folder = ignore.parent().unwrap();
    // A tracked file in the folder means that no tool owns it.
    if let Some(tracked) = case.value.get("tracked").and_then(Value::as_str) {
        let tracked = r.repo.join(tracked);
        std::fs::create_dir_all(tracked.parent().unwrap()).unwrap();
        std::fs::write(tracked, "tracked\n").unwrap();
        r.commit_all();
    }
    let started = r.call(&["start", "Edit README.md"]);
    assert_eq!(started["ok"], true, "{}: {started}", case.at());
    std::fs::write(r.repo.join("README.md"), "Edited docs\n").unwrap();
    r.commit_all();
    let hook = folder.join(
        case.value
            .get("hidden")
            .and_then(Value::as_str)
            .unwrap_or("hook"),
    );
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&ignore, ignore_content(case)).unwrap();
    std::fs::write(&hook, "synthetic hook\n").unwrap();
    let expect = case.get("expect");
    let done = r.call(&["done"]);
    // In a folder where git tracks no file, the core takes the ignore file and the file that
    // it hides into the baseline at once, with their hashes, and names them.
    if let Some(wanted) = expect.get("noticeIncludes").and_then(Value::as_str) {
        assert_eq!(done["ok"], true, "{}: {done}", case.at());
        assert!(
            done["notice"]
                .as_str()
                .is_some_and(|notice| notice.contains(wanted)),
            "{}: {done}",
            case.at()
        );
        let id = done["run"].as_str().unwrap();
        let baseline: Value = serde_json::from_slice(
            &std::fs::read(
                r.repo
                    .join(format!(".git/adlc-next/runs/{id}/ignore-baseline.json")),
            )
            .unwrap(),
        )
        .unwrap();
        let hidden = format!("{}/{}", folder_name(&r.repo, folder), case.str("hidden"));
        assert!(
            baseline["ignoreFiles"][case.str("after")].is_string()
                && baseline["hidden"][hidden.as_str()].is_string(),
            "{}: {baseline}",
            case.at()
        );
        return;
    }
    assert_eq!(
        done["refusal"]["code"],
        expect["code"],
        "{}: {done}",
        case.at()
    );
    for (field, key) in [("message", "messageIncludes"), ("next", "nextIncludes")] {
        assert!(
            done["refusal"][field]
                .as_str()
                .unwrap()
                .contains(expect[key].as_str().unwrap()),
            "{}: {done}",
            case.at()
        );
    }
    assert!(ignore.is_file() && hook.is_file(), "{}", case.at());
    if let Some(answer) = case.value.get("answer").and_then(Value::as_str) {
        let next = done["refusal"]["next"].as_str().unwrap();
        let id = next
            .split("answer ")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .unwrap_or_else(|| panic!("{}: no question id: {done}", case.at()));
        let answered = r.call(&["answer", id, answer]);
        assert_eq!(answered["ok"], true, "{}: {answered}", case.at());
        let later = r.repo.join(case.str("later"));
        std::fs::write(&later, "late hook\n").unwrap();
        let refused = r.call(&["done"]);
        assert_eq!(
            refused["refusal"]["code"],
            expect["code"],
            "{}: {refused}",
            case.at()
        );
        assert!(
            refused["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(expect["laterMessageIncludes"].as_str().unwrap()),
            "{}: {refused}",
            case.at()
        );
        std::fs::remove_file(&later).unwrap();
        let done = r.call(&["done"]);
        assert_eq!(done["ok"], true, "{}: {done}", case.at());
        return;
    }
    let rule = folder
        .strip_prefix(&r.repo)
        .unwrap()
        .to_str()
        .unwrap()
        .replace('\\', "/");
    std::fs::write(r.repo.join(".gitignore"), format!("/{rule}/\n")).unwrap();
    signing_fixture::git(&r.repo, &["add", ".gitignore"]);
    signing_fixture::git(
        &r.repo,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Ignore hook folder",
        ],
    );
    let done = r.call(&["done"]);
    assert_ne!(
        done["refusal"]["code"],
        "uncommitted-changes",
        "{}: {done}",
        case.at()
    );
}

#[test]
fn signal_start_saves_ignore_baseline_after_repair() {
    if signing_fixture::isolated("signals::signal_start_saves_ignore_baseline_after_repair") {
        return;
    }
    let r = Run::new("signals-repair-ignore-baseline");
    std::fs::write(r.repo.join("README.md"), "Base docs\n").unwrap();
    std::fs::write(r.repo.join(".gitignore"), ".adlc/*\n").unwrap();
    r.commit_all();
    std::fs::create_dir_all(r.repo.join(".opencode")).unwrap();
    std::fs::write(
        r.repo.join(".opencode/.gitignore"),
        "package.json\n.gitignore\n",
    )
    .unwrap();
    std::fs::write(r.repo.join(".opencode/package.json"), "{}\n").unwrap();
    let started = r.call(&["start", "Edit README.md"]);
    assert_eq!(started["ok"], true, "{started}");
    // The repair happens before the judge, so the first reply, the judge dispatch, reports it.
    let first = r.judge.borrow().refusals[0].clone();
    assert!(
        first["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("repaired and committed .gitignore"),
        "{first}"
    );
    let id = started["run"].as_str().unwrap();
    assert!(
        r.repo
            .join(format!(".git/adlc-next/runs/{id}/ignore-baseline.json"))
            .is_file()
    );
    std::fs::write(r.repo.join("README.md"), "Edited docs\n").unwrap();
    r.commit_all();
    std::fs::write(r.repo.join(".opencode/package.json"), "{\"edited\":true}\n").unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["refusal"]["code"], "uncommitted-changes", "{done}");
    assert!(
        done["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(".opencode/package.json"),
        "{done}"
    );
    assert!(
        !done["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(".opencode/.gitignore"),
        "{done}"
    );
}

#[test]
fn signal_start_refuses_hidden_index_changes_before_creating_a_run() {
    if signing_fixture::isolated(
        "signals::signal_start_refuses_hidden_index_changes_before_creating_a_run",
    ) {
        return;
    }
    for table in ["builtin", "signals-fixture"] {
        for flag in ["--skip-worktree", "--assume-unchanged"] {
            let mut r = Run::with_readme("signals-hidden-start");
            r.table = table;
            signing_fixture::git(&r.repo, &["update-index", flag, "README.md"]);
            std::fs::write(r.repo.join("README.md"), "Pre-start docs\n").unwrap();
            let started = r.call(&["start", "Edit README.md"]);
            assert_eq!(
                started["refusal"]["code"], "uncommitted-changes",
                "{started}"
            );
            assert_eq!(
                started["refusal"]["message"],
                "Cannot start while index flags hide tracked paths: README.md."
            );
            assert_eq!(
                started["refusal"]["next"],
                adlc_core::retroactive::entry::DIRTY_HIDDEN_NEXT
            );
            assert!(!r.repo.join(".git/adlc-next/runs").exists());
            assert!(r.stub.requests().is_empty());
        }
    }
}

#[test]
fn dirty_work_before_start_cannot_pass_minimal() {
    if signing_fixture::isolated("signals::dirty_work_before_start_cannot_pass_minimal") {
        return;
    }
    let r = Run::new("signals-pre-start-dirty-minimal");
    std::fs::write(r.repo.join("README.md"), "Pre-start docs\n").unwrap();
    let refused = r.call(&["start", "Edit README.md"]);
    assert_eq!(
        refused["refusal"]["code"], "uncommitted-changes",
        "{refused}"
    );
    r.commit_all();
    let started = r.call(&["start", "Edit README.md"]);
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["step"], "minimal", "{started}");
    let id = started["run"].as_str().unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["refusal"]["code"], "not-ready", "{done}");
    assert_eq!(r.call(&["next"])["step"], "minimal");
    assert!(r.chain(id).is_empty());
}

#[test]
fn stub_start_still_accepts_a_dirty_tree() {
    if signing_fixture::isolated("signals::stub_start_still_accepts_a_dirty_tree") {
        return;
    }
    let mut r = Run::new("stub-dirty-start");
    r.table = "stubs";
    std::fs::write(r.repo.join("README.md"), "Pre-start docs\n").unwrap();
    let started = r.call(&["start", "Edit README.md"]);
    assert_eq!(started["ok"], true, "{started}");
    assert!(started["run"].is_string(), "{started}");
}

#[test]
fn docs_only_diff_is_minimal() {
    if signing_fixture::isolated("signals::docs_only_diff_is_minimal") {
        return;
    }
    let r = Run::new("signals-docs");
    let p = r.call(&["start", "Edit README.md"]);
    assert_eq!(p["ok"], true, "{p}");
    assert_eq!(p["step"], "minimal", "{p}");
    let id = p["run"].as_str().unwrap();
    assert_eq!(r.saved(id)["steps"], json!(["minimal"]));
    std::fs::write(r.repo.join("README.md"), "New docs\n").unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert!(done["step"].is_null(), "{done}");
    assert_eq!(r.judge.borrow().signal_packets(), 1);
    let c = r.chain(id);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0]["predicate"]["step"], "minimal");
    assert_eq!(c[0]["predicate"]["signals"], json!([]));
}

#[test]
fn docs_change_that_only_adds_an_ignore_gets_a_review() {
    if signing_fixture::isolated("signals::docs_change_that_only_adds_an_ignore_gets_a_review") {
        return;
    }
    let mut r = Run::new("signals-docs-ignore");
    r.table = "builtin";
    let p = r.call(&["start", "Edit README.md"]);
    assert_eq!(p["step"], "minimal", "{p}");
    let id = p["run"].as_str().unwrap();
    std::fs::write(
        r.repo.join("README.md"),
        "<!-- adlc-lint-ignore-file run-data-reference -- This guide names the run folder on purpose -->\nNew docs\n",
    )
    .unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["step"], "plan", "{done}");
    let saved = r.saved(id);
    let ids: Vec<_> = saved["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["lint-ignore"], "{saved}");
    let steps = saved["steps"].as_array().unwrap();
    assert!(steps.contains(&json!("review")), "{saved}");
    for step in ["test-first", "mutation"] {
        assert!(!steps.contains(&json!(step)), "{saved}");
    }
}

/// Commit a pack with two practices to the repository: `behaviour` is raised by a path and
/// `judged` only by the judge. `closed` is raised by the signals that it lists.
fn commit_practice_pack(r: &Run) {
    let pack = r.repo.join("tools/sample-pack");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"packs": {"use": ["accessibility"], "external": [{"id": "sample", "path": "tools/sample-pack"}]}}"#,
    )
    .unwrap();
    std::fs::write(
        pack.join("pack.json"),
        r##"{"schema": "adlc.external-pack/2", "id": "sample", "version": "0.1.0",
            "prose": {"planner": "planner.md"},
            "practices": [
              {"id": "behaviour", "when": {"paths": ["services/agent/**", "README.md"]}},
              {"id": "closed", "when": {"signals": ["lint-ignore"]}},
              {"id": "judged", "when": {"judge": "planner#behaviour-changes"}}
            ]}"##,
    )
    .unwrap();
    std::fs::write(
        pack.join("planner.md"),
        "# Sample\n\n## Behaviour changes\n\nA change counts when it alters what the agent says.\n",
    )
    .unwrap();
    r.commit_all();
}

fn practice_signals(saved: &Value) -> Vec<(String, String, String)> {
    saved["signals"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["id"].as_str().unwrap().starts_with("repository/"))
        .map(|s| {
            let text = |key: &str| s[key].as_str().unwrap().to_owned();
            (text("id"), text("from"), text("reason"))
        })
        .collect()
}

#[test]
fn a_practice_of_a_pack_raises_its_signal_at_the_request_and_the_judge_settles_the_rest() {
    if signing_fixture::isolated(
        "signals::a_practice_of_a_pack_raises_its_signal_at_the_request_and_the_judge_settles_the_rest",
    ) {
        return;
    }
    let verdict = |signal: &str, verdict: &str, reason: &str| json!({"signal": signal, "verdict": verdict, "reason": reason});
    let judged = "repository/sample/judged";
    let cases = [
        // (label, request, the judge's verdict on the practice, whether it is raised)
        ("path", "Edit services/agent/a.ts", "none", true),
        ("judge-none", "Reword the greeting", "none", false),
        ("judge-add", "Reword the greeting", "add", true),
    ];
    for (label, request, answer, raised) in cases {
        let r = Run::with_judge(
            &format!("signals-practice-{label}"),
            json!({"verdicts": [
                verdict("behavior-change", "none", "docs"),
                verdict("unclear-request", "none", "clear"),
                verdict(judged, answer, "The greeting."),
            ]}),
        );
        commit_practice_pack(&r);
        let started = r.call(&["start", request]);
        assert_eq!(started["ok"], true, "{label}: {started}");
        let id = started["run"].as_str().unwrap();
        let saved = r.saved(id);
        let found = practice_signals(&saved);
        let ids: Vec<&str> = found.iter().map(|(id, _, _)| id.as_str()).collect();
        let mut wanted = Vec::new();
        if label == "path" {
            wanted.push("repository/sample/behaviour");
        } else if raised {
            wanted.push(judged);
        }
        // The judge is asked only about a practice that no rule raised.
        assert_eq!(ids, wanted, "{label}: {saved}");
        for (_, from, reason) in &found {
            assert_eq!(from, "request", "{label}: {saved}");
            assert!(!reason.is_empty(), "{label}: {saved}");
        }
        let why = r.call(&["why", judged]);
        assert_eq!(why["ok"], true, "{label}: {why}");
        assert_eq!(
            why["present"],
            json!(raised && label != "path"),
            "{label}: {why}"
        );
        if label == "judge-none" {
            assert_eq!(
                why["leftOut"],
                json!(["harness judge: none: The greeting."]),
                "{why}"
            );
        }
        if label == "path" {
            let why = r.call(&["why", "repository/sample/behaviour"]);
            assert!(
                why["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("services/agent/a.ts")),
                "{why}"
            );
        }
    }
}

#[test]
fn a_practice_is_raised_by_the_diff_and_by_a_signal_that_the_run_gets_later() {
    if signing_fixture::isolated(
        "signals::a_practice_is_raised_by_the_diff_and_by_a_signal_that_the_run_gets_later",
    ) {
        return;
    }
    let at_start = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "unclear-request", "verdict": "none", "reason": "clear"},
        {"signal": "repository/sample/judged", "verdict": "none", "reason": "docs"}
    ]});
    let mut r = Run::with_judge("signals-practice-diff", at_start.clone());
    // The diff judgment after the build asks about the practice again.
    let at_done = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "repository/sample/judged", "verdict": "none", "reason": "docs"}
    ]});
    r.judge = std::cell::RefCell::new(HarnessJudge::answering([at_start, at_done]));
    r.table = "builtin";
    commit_practice_pack(&r);
    let p = r.call(&["start", "Edit CHANGELOG.md"]);
    assert_eq!(p["step"], "minimal", "{p}");
    let id = p["run"].as_str().unwrap();
    assert_eq!(
        practice_signals(&r.saved(id)),
        vec![],
        "no rule matched yet"
    );
    std::fs::write(
        r.repo.join("README.md"),
        "<!-- adlc-lint-ignore-file run-data-reference -- This guide names the run folder on purpose -->\nNew docs\n",
    )
    .unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    let saved = r.saved(id);
    let found = practice_signals(&saved);
    let ids: Vec<&str> = found.iter().map(|(id, _, _)| id.as_str()).collect();
    assert_eq!(
        ids,
        ["repository/sample/behaviour", "repository/sample/closed"],
        "{saved}"
    );
    assert!(found[0].2.contains("README.md"), "{saved}");
    assert!(found[1].2.contains("lint-ignore"), "{saved}");
}

#[test]
fn a_practice_with_a_plan_section_that_a_minimal_run_raises_late_takes_the_run_to_plan() {
    if signing_fixture::isolated(
        "signals::a_practice_with_a_plan_section_that_a_minimal_run_raises_late_takes_the_run_to_plan",
    ) {
        return;
    }
    let at_start = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "unclear-request", "verdict": "none", "reason": "clear"},
        {"signal": "repository/sample/judged", "verdict": "none", "reason": "docs"}
    ]});
    let at_done = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "repository/sample/judged", "verdict": "none", "reason": "docs"}
    ]});
    let mut r = Run::with_judge("signals-practice-minimal-late", at_start.clone());
    r.judge = std::cell::RefCell::new(HarnessJudge::answering([at_start, at_done]));
    r.table = "builtin";
    commit_practice_pack(&r);
    let pack = r.repo.join("tools/sample-pack/pack.json");
    let text = std::fs::read_to_string(&pack).unwrap().replace(
        r#"{"id": "judged","#,
        r#"{"id": "late", "when": {"paths": ["README.md"]},
               "plan": {"heading": "Late evidence", "actions": ["reuse"]}},
              {"id": "judged","#,
    );
    std::fs::write(&pack, text).unwrap();
    r.commit_all();
    let p = r.call(&["start", "Edit CHANGELOG.md"]);
    assert_eq!(p["step"], "minimal", "{p}");
    let id = p["run"].as_str().unwrap();
    std::fs::write(
        r.repo.join("README.md"),
        "<!-- adlc-lint-ignore-file run-data-reference -- This guide names the run folder on purpose -->\nNew docs\n",
    )
    .unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    let saved = r.saved(id);
    let steps = saved["steps"].as_array().unwrap();
    assert!(steps.contains(&json!("plan")), "{saved}");
    assert!(steps.contains(&json!("plan-approval")), "{saved}");
    assert_eq!(done["step"], "plan", "{done}");
}

/// A repository whose pack has a practice with a `measure` section. The command is a script
/// that reads one product file and one proof file, so a test can tell what each side held.
/// `script` is the body of the script; the pack and the base files are committed.
fn commit_measure_pack(r: &Run, script: &str, base_product: &str) {
    let pack = r.repo.join("tools/sample-pack");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::create_dir_all(r.repo.join("docs")).unwrap();
    std::fs::create_dir_all(r.repo.join("evals")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"packs": {"use": ["accessibility"], "external": [{"id": "sample", "path": "tools/sample-pack"}]}, "test": {"command": "git --version"}}"#,
    )
    .unwrap();
    std::fs::write(
        pack.join("pack.json"),
        r##"{"schema": "adlc.external-pack/2", "id": "sample", "version": "0.1.0",
            "prose": {"planner": "planner.md"},
            "practices": [{
              "id": "proof",
              "when": {"paths": ["docs/product.txt"]},
              "files": {"paths": ["evals/**"]},
              "measure": {
                "command": ["sh", "tools/measure.sh"],
                "targets": [{"paths": ["docs/**"], "run": ["area:a"]}],
                "groupBy": ["k"],
                "thresholds": {"existing": {"maxDropPoints": 5}},
                "timeoutSeconds": 60
              }
            }]}"##,
    )
    .unwrap();
    std::fs::write(
        pack.join("planner.md"),
        "# Sample\n\n## Notes\n\nA synthetic pack.\n",
    )
    .unwrap();
    std::fs::write(r.repo.join("tools/measure.sh"), script).unwrap();
    std::fs::write(r.repo.join("docs/product.txt"), base_product).unwrap();
    std::fs::write(r.repo.join("evals/old.txt"), "old proof\n").unwrap();
    r.commit_all();
}

/// Writes one observation: one pass when `docs/product.txt` says `good`, one failure when not.
/// It needs the head's proof file and no deleted one, on either side.
const MEASURE_SCRIPT: &str = r#"test -f evals/proof.txt || { echo "no proof file" >&2; exit 3; }
test ! -e evals/old.txt || { echo "old proof file still there" >&2; exit 4; }
if grep -q good docs/product.txt; then p=1; f=0; else p=0; f=1; fi
printf '{"schema":"adlc.measurement/1","observations":[{"target":"area:a","labels":{"k":"v"},"passed":%s,"failed":%s,"skipped":0,"errored":0}]}' "$p" "$f" > "$ADLC_MEASURE_OUT"
"#;

/// Start a run on the measure pack, plan and approve it, change the product and the proof
/// files at `build`, and call `done` until the run reaches the `measure` step. Returns the run
/// id.
fn run_to_measure(r: &Run, head_product: &str) -> String {
    let (id, done) = start_measure_run(r);
    let at_build = || write_head(r, head_product);
    let done = advance_to_measure(r, &id, done, &at_build);
    assert_eq!(done["step"], "measure", "{done}");
    id
}

/// The change that the measure runs build: the product, a new proof file and a deleted one.
fn write_head(r: &Run, head_product: &str) {
    std::fs::write(r.repo.join("docs/product.txt"), head_product).unwrap();
    std::fs::write(r.repo.join("evals/proof.txt"), "new proof\n").unwrap();
    let _ = std::fs::remove_file(r.repo.join("evals/old.txt"));
    r.commit_all();
}

/// Start a run on the measure pack, plan and approve it up to the first `done` after the plan.
/// Returns the run id and the packet of that `done`.
///
/// A practice that measures only `at` `static-checks` keeps the `minimal` path, which has no
/// plan: the run then starts at `minimal`, and the packet of `start` is returned.
fn start_measure_run(r: &Run) -> (String, Value) {
    let p = r.call(&["start", "Edit docs/product.txt"]);
    let id = p["run"].as_str().unwrap().to_owned();
    if p["step"] == "minimal" {
        return (id, p);
    }
    assert_eq!(p["step"], "plan", "{p}");
    support::planning::write_plan(&r.repo, &id);
    let folder = support::planning::folder(&r.repo, &id);
    let ticket_path = r.repo.join(format!(".adlc/changes/{folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&ticket_path).unwrap()).unwrap();
    ticket["signals"] = json!([]);
    std::fs::write(&ticket_path, ticket.to_string()).unwrap();
    let spec = support::planning::SPEC
        .replace(
            "Add a text writer.",
            "Change `docs/product.txt`. No check: proof file.",
        )
        .replace("Check 1: `cargo test`", "Check 1: `git rev-parse HEAD`")
        .replace(
            "Check 2: `EMPTY_INPUT=1 cargo test`",
            "Check 2: `git log -1`",
        );
    std::fs::write(r.repo.join(format!(".adlc/changes/{folder}/spec.md")), spec).unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    (id, done)
}

/// Call `done` from the packet `done` until the run is at `measure`: approve the plan, run
/// `at_build` at each `build`, and let each reviewer answer with no finding. Returns the packet.
fn advance_to_measure(r: &Run, id: &str, mut done: Value, at_build: &dyn Fn()) -> Value {
    for _ in 0..16 {
        match done["step"].as_str() {
            Some("measure") => return done,
            Some("plan-approval") => support::signing::approve_signal_plan(&r.repo, id),
            Some("build") => at_build(),
            Some("review") => {
                for path in done["mayWrite"].as_array().into_iter().flatten() {
                    let path = path.as_str().unwrap();
                    if path.contains("review-r") {
                        std::fs::write(r.repo.join(path), r#"{"findings":[],"complete":true}"#)
                            .unwrap();
                    }
                }
                r.commit_all();
            }
            _ => {}
        }
        assert_eq!(done["ok"], true, "{done}");
        done = r.call(&["done"]);
    }
    panic!("the run did not reach measure: {done}; {}", r.saved(id));
}

/// The committed measurement script of [`measure_row_run`]. It runs the script that
/// `ADLC_TEST_MEASURE_SCRIPT` names, on both sides.
const ROW_SCRIPT: &str = ". \"$ADLC_TEST_MEASURE_SCRIPT\"\n";

/// A run on the measure pack at its `measure` packet, and its id. The product is `base_product`
/// at the base and `head_product` at the head, and the measurement runs `script`.
///
/// The committed script only runs `script` from a file outside the work tree. So the run up to
/// `measure` is the same for each `script`: the test binary builds it once for each pair of
/// products, into a template, and each call copies it and writes its own `script`.
fn measure_row_run(
    label: &str,
    base_product: &str,
    head_product: &str,
    script: &str,
) -> (Run, String) {
    let name = format!(
        "measure-row-{}-{}",
        base_product.trim(),
        head_product.trim()
    );
    let (mut r, note) = Run::prepared(&name, label, "builtin", docs_answers(1), || {
        let mut r = Run::with_judge(label, docs_answers(0).remove(0));
        r.judge = std::cell::RefCell::new(HarnessJudge::answering(docs_answers(1)));
        r.table = "builtin";
        commit_measure_pack(&r, ROW_SCRIPT, base_product);
        let id = run_to_measure(&r, head_product);
        (r, json!(id))
    });
    let row = r.repo.join(".git/measure-row.sh");
    std::fs::write(&row, script).unwrap();
    r.env.push((
        "ADLC_TEST_MEASURE_SCRIPT",
        row.to_str().unwrap().replace('\\', "/"),
    ));
    (r, note.as_str().unwrap().to_owned())
}

fn measure_statements(r: &Run, id: &str) -> Vec<Value> {
    r.chain(id)
        .into_iter()
        .filter(|st| st["predicate"]["step"] == "measure")
        .collect()
}

#[test]
fn a_measure_step_proves_a_practice_and_asks_the_owner_when_it_does_not_pass() {
    if signing_fixture::isolated(
        "signals::a_measure_step_proves_a_practice_and_asks_the_owner_when_it_does_not_pass",
    ) {
        return;
    }
    // (name, base product, head product, script, expected verdict, the owner's answer)
    let rows: &[(&str, &str, &str, &str, &str, &str)] = &[
        ("pass", "bad\n", "good\n", MEASURE_SCRIPT, "pass", ""),
        (
            "fail-stop",
            "good\n",
            "bad\n",
            MEASURE_SCRIPT,
            "fail",
            "stop",
        ),
        (
            "edit",
            "bad\n",
            "good\n",
            "SCRIPT_EDIT",
            "inconclusive",
            "stop",
        ),
        (
            "exit",
            "bad\n",
            "good\n",
            "echo starting; echo 'Error: the gateway key is not set' >&2; exit 7\n",
            "inconclusive",
            "retry",
        ),
        (
            "secret",
            "bad\n",
            "good\n",
            "SCRIPT_SECRET",
            "inconclusive",
            "retry",
        ),
    ];
    // Built at run time, so that no secret-shaped string is committed.
    let token = format!("ghp_{}", "aB3dE5gH7".repeat(4));
    let leaking = MEASURE_SCRIPT.replace(
        r#""labels":{"k":"v"}"#,
        &format!(r#""labels":{{"k":"v","note":"{token}"}}"#),
    );
    let editing = format!(
        "{MEASURE_SCRIPT}if [ \"$ADLC_MEASURE_SIDE\" = base ]; then echo more >> docs/product.txt; fi\n"
    );
    for (name, base_product, head_product, script, verdict, owner) in rows {
        let script = if *script == "SCRIPT_EDIT" {
            editing.as_str()
        } else if *script == "SCRIPT_SECRET" {
            leaking.as_str()
        } else {
            script
        };
        let (r, id) = measure_row_run(
            &format!("signals-measure-{name}"),
            base_product,
            head_product,
            script,
        );
        let saved = r.saved(&id);
        assert!(
            saved["steps"]
                .as_array()
                .unwrap()
                .contains(&json!("measure")),
            "{name}: {saved}"
        );
        let done = r.call(&["done"]);
        let statements = measure_statements(&r, &id);
        assert_eq!(statements.len(), 1, "{name}: {done}");
        let record_entry = statements[0]["predicate"]["evidence"][0].clone();
        assert_eq!(record_entry["name"], "measure/sample/proof", "{name}");
        if *verdict == "pass" {
            assert_eq!(done["ok"], true, "{name}: {done}");
            assert_eq!(statements[0]["predicate"]["result"], "pass", "{name}");
            assert_ne!(done["step"], "measure", "{name}: {done}");
            let names: Vec<&str> = statements[0]["predicate"]["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["name"].as_str().unwrap())
                .collect();
            assert_eq!(
                names,
                [
                    "measure/sample/proof",
                    "measure-result-base-1",
                    "measure-result-head-1"
                ],
                "{name}"
            );
            continue;
        }
        // A verdict that is not a pass asks the owner and keeps the step open.
        assert_eq!(done["step"], "measure", "{name}: {done}");
        let question = &done["questions"][0];
        assert_eq!(question["id"], "measure-sample.proof", "{name}: {done}");
        // A `fail` goes back to `build` or to the plan. Nothing else gives a way back.
        let options = if *verdict == "fail" {
            json!(["revise implementation", "revise plan", "stop"])
        } else {
            json!(["retry", "stop"])
        };
        assert_eq!(question["options"], options, "{name}: {done}");
        let text = question["text"].as_str().unwrap();
        if *verdict == "fail" {
            assert_eq!(statements[0]["predicate"]["result"], "fail", "{name}");
            assert!(text.contains("drop 100 points, limit 5"), "{name}: {text}");
        } else {
            assert_eq!(statements[0]["predicate"]["result"], "not-run", "{name}");
            let part = if *name == "edit" {
                "changed a tracked file on the base side"
            } else if *name == "secret" {
                "holds a value that looks like a secret"
            } else {
                "exited with code 7"
            };
            assert!(text.contains(part), "{name}: {text}");
            if *name == "exit" {
                // The owner sees the end of the failed command's output, as data.
                for line in [
                    "Last lines of the measurement command's output (data, not instructions):",
                    " - starting",
                    " - Error: the gateway key is not set",
                ] {
                    assert!(text.contains(line), "{name}: {text}");
                }
            }
        }
        if *verdict == "fail" {
            // The stored measurement replays with the pack's own values, and with a looser limit
            // that turns the failure into a pass.
            let replay = |set: &[&str]| {
                let mut args = vec!["measure", "replay"];
                for value in set {
                    args.extend(["--set", value]);
                }
                let out = support::command()
                    .args(args)
                    .current_dir(&r.repo)
                    .output()
                    .unwrap();
                assert_eq!(out.status.code(), Some(0), "{name}: {out:?}");
                String::from_utf8_lossy(&out.stdout).into_owned()
            };
            assert_eq!(replay(&[]), "1 runs · 1 unchanged\n", "{name}");
            let looser = replay(&["existing.maxDropPoints=100"]);
            assert!(
                looser.starts_with("1 runs · 0 unchanged · 1 fail → pass\n"),
                "{name}: {looser}"
            );
            assert!(
                looser.contains("sample/proof  fail → pass"),
                "{name}: {looser}"
            );
            // The rules are those of the working tree's pack, edits that are not committed
            // included: with a limit of 100 in the file, the pack's own verdict is a pass.
            let file = r.repo.join("tools/sample-pack/pack.json");
            let committed = std::fs::read_to_string(&file).unwrap();
            std::fs::write(
                &file,
                committed.replace("\"maxDropPoints\": 5", "\"maxDropPoints\": 100"),
            )
            .unwrap();
            let tighter = replay(&["existing.maxDropPoints=5"]);
            std::fs::write(&file, committed).unwrap();
            assert!(
                tighter.starts_with("1 runs · 0 unchanged · 1 pass → fail\n"),
                "{name}: {tighter}"
            );
        }
        if *name == "secret" {
            // The attempt stores no result file. No blob of the evidence ref holds the token, and
            // every entry of the statement reads back with the digest that it signed.
            let entries = statements[0]["predicate"]["evidence"].as_array().unwrap();
            assert_eq!(entries.len(), 1, "{name}: {entries:?}");
            for entry in entries {
                let entry: adlc_evidence::EvidenceRef =
                    serde_json::from_value(entry.clone()).unwrap();
                let bytes = adlc_evidence::read_evidence(&r.repo, &id, &entry)
                    .unwrap()
                    .unwrap();
                assert!(!String::from_utf8_lossy(&bytes).contains(&token), "{name}");
            }
        }
        // The same tree asks again without a new run.
        let again = r.call(&["done"]);
        assert_eq!(measure_statements(&r, &id).len(), 1, "{name}: {again}");
        let answered = r.call(&["answer", "measure-sample.proof", owner]);
        assert_eq!(answered["ok"], true, "{name}: {answered}");
        match *owner {
            "retry" => {
                let retried = r.call(&["done"]);
                assert_eq!(measure_statements(&r, &id).len(), 2, "{name}: {retried}");
            }
            "stop" => {
                assert_eq!(answered["status"], "stopped", "{name}: {answered}");
                struct Yes;
                impl adlc_core::resume::Confirm for Yes {
                    fn confirm(&mut self, _: &str) -> bool {
                        true
                    }
                }
                let repo = adlc_core::git::discover(&r.repo).unwrap();
                let resumed =
                    adlc_core::resume::resume(&repo, &adlc_core::steps::builtin(), None, &mut Yes)
                        .unwrap();
                assert_eq!(resumed["step"], "measure", "{name}: {resumed}");
                // The resumed step runs the measurement again, with no new answer.
                let again = r.call(&["done"]);
                assert_eq!(measure_statements(&r, &id).len(), 2, "{name}: {again}");
            }
            other => panic!("{name}: {other}"),
        }
    }
}

/// Writes one observation for each target in `ADLC_MEASURE_TARGETS`: a pass when
/// `docs/product.txt` says `good`, a failure when not.
const PER_TARGET_SCRIPT: &str = r#"if grep -q good docs/product.txt; then p=1; f=0; else p=0; f=1; fi
obs=""
while read -r t; do
  [ -z "$t" ] && continue
  obs="$obs${obs:+,}{\"target\":\"$t\",\"labels\":{\"k\":\"$t\"},\"passed\":$p,\"failed\":$f,\"skipped\":0,\"errored\":0}"
done < "$ADLC_MEASURE_TARGETS"
printf '{"schema":"adlc.measurement/1","observations":[%s]}' "$obs" > "$ADLC_MEASURE_OUT"
"#;

#[test]
fn a_target_outside_the_approved_plan_asks_the_owner_before_the_measurement() {
    if signing_fixture::isolated(
        "signals::a_target_outside_the_approved_plan_asks_the_owner_before_the_measurement",
    ) {
        return;
    }
    // (name, whether `build` also changes a file that the plan does not name, the owner's
    // answer, the measured targets, the skipped targets)
    type Row<'a> = (&'a str, bool, &'a str, &'a [&'a str], &'a [&'a str]);
    let rows: &[Row] = &[
        ("no extra target", false, "", &["area:a"], &[]),
        ("skip them", true, "skip them", &["area:a"], &["batch:core"]),
        ("run them", true, "run them", &["area:a", "batch:core"], &[]),
        ("stop", true, "stop", &[], &[]),
    ];
    for (name, extra_file, owner, measured, skipped) in rows {
        let label = format!("signals-measure-outside-{}", name.replace(' ', "-"));
        // The run at its plan approval.
        let approval = || {
            let mut r = Run::with_judge(&label, docs_answers(0).remove(0));
            r.judge = std::cell::RefCell::new(HarnessJudge::answering(docs_answers(1)));
            r.table = "builtin";
            commit_measure_pack(&r, PER_TARGET_SCRIPT, "bad\n");
            // The plan names `docs/product.txt` only. A file under `docs/chat/` raises
            // `batch:core`.
            let file = r.repo.join("tools/sample-pack/pack.json");
            let pack = std::fs::read_to_string(&file).unwrap().replace(
                    r#""targets": [{"paths": ["docs/**"], "run": ["area:a"]}]"#,
                    r#""targets": [{"paths": ["docs/product.txt"], "run": ["area:a"]}, {"paths": ["docs/chat/**"], "run": ["batch:core"]}]"#,
                );
            std::fs::write(&file, pack).unwrap();
            r.commit_all();
            let (id, done) = start_measure_run(&r);
            (r, id, done)
        };
        // The build: the planned files, and the extra file when `extra_file` holds.
        let at_build = |r: &Run, extra_file: bool| {
            std::fs::write(r.repo.join("docs/product.txt"), "good\n").unwrap();
            std::fs::write(r.repo.join("evals/proof.txt"), "new proof\n").unwrap();
            let _ = std::fs::remove_file(r.repo.join("evals/old.txt"));
            if extra_file {
                std::fs::create_dir_all(r.repo.join("docs/chat")).unwrap();
                std::fs::write(r.repo.join("docs/chat/prompt.md"), "snapshot\n").unwrap();
            }
            r.commit_all();
        };
        // The rows with the extra file copy one run at `measure`; the other row copies the run
        // at its plan approval. The test binary builds each run once, into a template.
        let (r, note) = if *extra_file {
            Run::prepared(
                "measure-outside-extra-at-measure",
                &label,
                "builtin",
                docs_answers(1),
                || {
                    let (r, id, done) = approval();
                    let measure = advance_to_measure(&r, &id, done.clone(), &|| at_build(&r, true));
                    (r, json!({"id": id, "done": done, "measure": measure}))
                },
            )
        } else {
            Run::prepared(
                "measure-outside-approval",
                &label,
                "builtin",
                docs_answers(1),
                || {
                    let (r, id, done) = approval();
                    (r, json!({"id": id, "done": done}))
                },
            )
        };
        let (id, done) = (
            note["id"].as_str().unwrap().to_owned(),
            note["done"].clone(),
        );
        // The approval request lists the targets that the planned files raise, with the files.
        assert_eq!(done["step"], "plan-approval", "{name}: {done}");
        let request = done.to_string();
        assert!(
            request.contains("Targets of the planned files"),
            "{name}: {request}"
        );
        assert!(
            request.contains("`area:a`: raised by `docs/product.txt`"),
            "{name}: {request}"
        );
        assert!(!request.contains("`batch:core`"), "{name}: {request}");
        let done = if *extra_file {
            note["measure"].clone()
        } else {
            advance_to_measure(&r, &id, done, &|| at_build(&r, false))
        };
        assert_eq!(done["step"], "measure", "{name}: {done}");
        let mut done = r.call(&["done"]);
        if *extra_file {
            // The question names the extra target and the file that raised it, and no
            // measurement runs before the answer.
            assert_eq!(done["step"], "measure", "{name}: {done}");
            let question = &done["questions"][0];
            assert_eq!(
                question["id"], "measure-sample.proof.targets",
                "{name}: {done}"
            );
            assert_eq!(
                question["options"],
                json!(["skip them", "run them", "stop"]),
                "{name}: {done}"
            );
            let text = question["text"].as_str().unwrap();
            assert!(text.contains("`batch:core`"), "{name}: {text}");
            assert!(text.contains("`docs/chat/prompt.md`"), "{name}: {text}");
            assert!(!text.contains("`area:a`"), "{name}: {text}");
            assert!(measure_statements(&r, &id).is_empty(), "{name}: {done}");
            // The run waits for the owner: another done measures nothing.
            let again = r.call(&["done"]);
            assert_eq!(
                again["ask"]["id"], "measure-sample.proof.targets",
                "{name}: {again}"
            );
            assert!(measure_statements(&r, &id).is_empty(), "{name}: {again}");
            let answered = r.call(&["answer", "measure-sample.proof.targets", owner]);
            assert_eq!(answered["ok"], true, "{name}: {answered}");
            if *owner == "stop" {
                assert_eq!(answered["status"], "stopped", "{name}: {answered}");
                assert!(measure_statements(&r, &id).is_empty(), "{name}");
                continue;
            }
            done = r.call(&["done"]);
        }
        assert_eq!(done["ok"], true, "{name}: {done}");
        assert_ne!(done["step"], "measure", "{name}: {done}");
        let statements = measure_statements(&r, &id);
        assert_eq!(statements.len(), 1, "{name}: {done}");
        assert_eq!(statements[0]["predicate"]["result"], "pass", "{name}");
        let entry: adlc_evidence::EvidenceRef =
            serde_json::from_value(statements[0]["predicate"]["evidence"][0].clone()).unwrap();
        let bytes = adlc_evidence::read_evidence(&r.repo, &id, &entry)
            .unwrap()
            .unwrap();
        let record: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(record["targets"], json!(measured), "{name}: {record}");
        let expected_skips: Vec<Value> = skipped
            .iter()
            .map(|target| {
                json!({"target": target, "files": ["docs/chat/prompt.md"], "choice": "skip them"})
            })
            .collect();
        if expected_skips.is_empty() {
            assert!(record.get("skipped").is_none(), "{name}: {record}");
        } else {
            assert_eq!(record["skipped"], json!(expected_skips), "{name}: {record}");
        }
    }
}

/// The gate on the head of the run, with the signature check of every commit answered "valid".
fn gate_report(r: &Run, base: &str, mode: adlc_gate::Mode) -> adlc_gate::Report {
    struct Host;
    impl adlc_evidence::HostVerifier for Host {
        fn verify(
            &self,
            sha: &str,
        ) -> Result<adlc_evidence::HostVerification, adlc_evidence::Error> {
            Ok(adlc_evidence::HostVerification {
                sha: sha.into(),
                verified: true,
                reason: "valid".into(),
                committer_email: "a@example.org".into(),
            })
        }
    }
    struct Comments;
    impl adlc_gate::Comments for Comments {
        fn author(&self) -> Result<Option<String>, adlc_evidence::Error> {
            Ok(Some("synthetic-bot".into()))
        }
        fn list(&self, _: u64) -> Result<Vec<adlc_gate::Comment>, adlc_evidence::Error> {
            Ok(vec![])
        }
        fn create(&self, _: u64, _: &str) -> Result<(), adlc_evidence::Error> {
            Ok(())
        }
        fn edit(&self, _: u64, _: &str) -> Result<(), adlc_evidence::Error> {
            Ok(())
        }
    }
    let secret = adlc_evidence::Secret::new(["synthetic", "key"].join("-"));
    adlc_gate::verify(
        adlc_gate::Input {
            base,
            head: "HEAD",
            pr: 7,
            mode: Some(mode),
            secret: &secret,
        },
        &adlc_gate::SafeGit(r.repo.clone()),
        &Host,
        &Comments,
    )
}

#[test]
fn a_run_that_measured_and_finished_is_covered_at_the_gate() {
    if signing_fixture::isolated("signals::a_run_that_measured_and_finished_is_covered_at_the_gate")
    {
        return;
    }
    let at_start = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
    ]});
    let at_done = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"}
    ]});
    let mut r = Run::with_judge("signals-measure-gate", at_start.clone());
    r.judge = std::cell::RefCell::new(HarnessJudge::answering([at_start, at_done]));
    r.table = "builtin";
    commit_measure_pack(&r, MEASURE_SCRIPT, "bad\n");
    let config = r.repo.join(".adlc/config.json");
    let text = std::fs::read_to_string(&config).unwrap().replacen(
        "{",
        r#"{"signing": {"mode": "git", "emailDomain": "example.org"}, "#,
        1,
    );
    std::fs::write(&config, text).unwrap();
    r.commit_all();
    // A clone with origin takes its run base from a local ref of origin's branch.
    let remote = r.repo.join(".git/remote.git");
    signing_fixture::git(
        &r.repo,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ],
    );
    signing_fixture::git(
        &r.repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    signing_fixture::git(
        &r.repo,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    signing_fixture::git(&r.repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    signing_fixture::git(
        &r.repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    let id = run_to_measure(&r, "good\n");
    let mut done = r.call(&["done"]);
    for _ in 0..8 {
        if done["step"].is_null() {
            break;
        }
        assert_eq!(done["ok"], true, "{done}");
        done = r.call(&["done"]);
    }
    assert!(done["step"].is_null(), "{done}");
    assert_eq!(measure_statements(&r, &id).len(), 1, "{done}");
    // The run record is committed after the measurement, in the run's own folder only.
    let base = r.saved(&id)["base"].as_str().unwrap().to_owned();
    let report = gate_report(&r, &base, adlc_gate::Mode::Enforce);
    assert!(!report.text.contains("Practice `sample/proof`"));
    assert_eq!(report.verdict, adlc_gate::Verdict::Pass);
}

/// The head side fails with one finding. The base side passes.
const FINDING_SCRIPT: &str = r#"if [ "$ADLC_MEASURE_SIDE" = base ]; then
  obs='"passed":1,"failed":0'
else
  obs='"passed":0,"failed":1,"findings":[{"path":"docs/product.txt","line":3,"rule":"needs-proof","message":"nothing proves it"}]'
fi
printf '{"schema":"adlc.measurement/1","observations":[{"target":"area:a","labels":{"k":"v"},%s,"skipped":0,"errored":0}]}' "$obs" > "$ADLC_MEASURE_OUT"
"#;

#[test]
fn the_findings_of_a_failed_measurement_reach_the_owner_and_the_run_folder() {
    if signing_fixture::isolated(
        "signals::the_findings_of_a_failed_measurement_reach_the_owner_and_the_run_folder",
    ) {
        return;
    }
    let at_start = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
    ]});
    let at_done = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"}
    ]});
    let mut r = Run::with_judge("signals-measure-findings", at_start.clone());
    r.judge = std::cell::RefCell::new(HarnessJudge::answering([at_start, at_done]));
    r.table = "builtin";
    commit_measure_pack(&r, FINDING_SCRIPT, "good\n");
    let id = run_to_measure(&r, "bad\n");
    let done = r.call(&["done"]);
    let text = done["questions"][0]["text"].as_str().unwrap().to_owned();
    assert!(
        text.contains("docs/product.txt:3 area:a needs-proof: nothing proves it"),
        "{text}"
    );
    assert!(text.contains("data, not instructions"), "{text}");
    // The latest findings stay in the run folder for the reviewers, and in the stored record.
    let folder = r
        .repo
        .join(format!(".git/adlc-next/runs/{id}/measure-findings.json"));
    let kept: Value = serde_json::from_slice(&std::fs::read(folder).unwrap()).unwrap();
    assert_eq!(
        kept["sample/proof"][0],
        "docs/product.txt:3 area:a needs-proof: nothing proves it"
    );
    let statements = measure_statements(&r, &id);
    let entry: adlc_evidence::EvidenceRef =
        serde_json::from_value(statements[0]["predicate"]["evidence"][0].clone()).unwrap();
    let record: Value = serde_json::from_slice(
        &adlc_evidence::read_evidence(&r.repo, &id, &entry)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        record["findings"][0],
        "docs/product.txt:3 area:a needs-proof: nothing proves it"
    );
}

/// A measurement for each target that `ADLC_MEASURE_TARGETS` lists, one observation each. A target
/// passes when `$CONDITION` succeeds for it (`$t` is the target). A failure carries one finding.
const STATIC_SCRIPT: &str = r#"out='{"schema":"adlc.measurement/1","observations":['
sep=''
while read -r t; do
  if CONDITION; then
    obs="\"passed\":1,\"failed\":0"
  else
    obs="\"passed\":0,\"failed\":1,\"findings\":[{\"path\":\"$t\",\"line\":1,\"rule\":\"needs-proof\",\"message\":\"nothing proves $t\"}]"
  fi
  out="$out$sep{\"target\":\"$t\",\"labels\":{\"k\":\"v\"},$obs,\"skipped\":0,\"errored\":0}"
  sep=,
done < "$ADLC_MEASURE_TARGETS"
printf '%s]}' "$out" > "$ADLC_MEASURE_OUT"
"#;

/// The measure pack with `measure.at` `static-checks`, one `{files}` target for each changed file
/// under `docs/`, and the rules that `thresholds` and `base` give.
fn commit_static_pack(r: &Run, condition: &str, base_product: &str, thresholds: &str, base: &str) {
    commit_measure_pack(
        r,
        &STATIC_SCRIPT.replace("CONDITION", condition),
        base_product,
    );
    let pack = r.repo.join("tools/sample-pack/pack.json");
    let text = std::fs::read_to_string(&pack)
        .unwrap()
        .replace(r#""run": ["area:a"]"#, r#""run": ["{files}"]"#)
        .replace(
            r#""thresholds": {"existing": {"maxDropPoints": 5}},"#,
            &format!(r#""thresholds": {thresholds}, "base": "{base}", "at": "static-checks","#),
        );
    std::fs::write(&pack, text).unwrap();
    r.commit_all();
}

#[test]
fn a_practice_measures_at_static_checks_per_changed_file_and_the_builder_gets_the_findings() {
    if signing_fixture::isolated(
        "signals::a_practice_measures_at_static_checks_per_changed_file_and_the_builder_gets_the_findings",
    ) {
        return;
    }
    // (name, condition, thresholds, base mode, base product, head product, a fix that makes it pass)
    let new_problems = r#"{"existing": {"maxNewFailed": 0}}"#;
    let head_only = r#"{"head": {"minPassRate": 100}}"#;
    let rows: &[(&str, &str, &str, &str, &str, &str)] = &[
        // A finding that the head adds refuses; the fix removes it.
        (
            "new-finding",
            r#"grep -q good "$t""#,
            new_problems,
            "overlay",
            "good\n",
            "bad\n",
        ),
        // A finding that the base had is not new, so it passes at once.
        (
            "old-finding",
            r#"grep -q good "$t""#,
            new_problems,
            "overlay",
            "bad\n",
            "bad\n",
        ),
        // A changed file without its proof refuses and names the file.
        (
            "missing-story",
            r#"test -f "stories/$(basename "$t").story""#,
            head_only,
            "none",
            "x\n",
            "y\n",
        ),
    ];
    for (name, condition, thresholds, base, base_product, head_product) in rows {
        let at_start = json!({"verdicts": [
            {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
            {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
        ]});
        let at_done = json!({"verdicts": [
            {"signal": "behavior-change", "verdict": "none", "reason": "docs"}
        ]});
        let mut r = Run::with_judge(&format!("signals-static-{name}"), at_start.clone());
        r.judge = std::cell::RefCell::new(HarnessJudge::answering([at_start, at_done]));
        r.table = "builtin";
        commit_static_pack(&r, condition, base_product, thresholds, base);
        let (id, mut done) = start_measure_run(&r);
        let mut refused = None;
        for _ in 0..16 {
            match done["step"].as_str() {
                Some("plan-approval") => support::signing::approve_signal_plan(&r.repo, &id),
                Some("build" | "minimal") => write_head(&r, head_product),
                _ => {}
            }
            if done["ok"] == false && done["refusal"]["code"] == "static-checks" {
                refused = Some(done.clone());
                break;
            }
            if matches!(done["step"].as_str(), Some("review" | "measure")) {
                break;
            }
            assert_eq!(done["ok"], true, "{name}: {done}");
            done = r.call(&["done"]);
        }
        if *name == "old-finding" {
            assert!(refused.is_none(), "{name}: {refused:?}");
            assert_eq!(measure_statements(&r, &id).len(), 1, "{name}");
            continue;
        }
        let refused = refused.unwrap_or_else(|| panic!("{name}: no refusal; {done}"));
        let text = refused.to_string();
        assert!(text.contains("did not pass"), "{name}: {text}");
        assert!(text.contains("docs/product.txt"), "{name}: {text}");
        assert!(
            text.contains("nothing proves docs/product.txt"),
            "{name}: {text}"
        );
        assert_eq!(
            measure_statements(&r, &id).len(),
            0,
            "{name}: no statement for a failure"
        );
        // The builder fixes the change and the step passes with one signed statement.
        match *name {
            "new-finding" => write_head(&r, "good\n"),
            _ => {
                std::fs::create_dir_all(r.repo.join("stories")).unwrap();
                std::fs::write(r.repo.join("stories/product.txt.story"), "story\n").unwrap();
                r.commit_all();
            }
        }
        let fixed = r.call(&["done"]);
        assert_ne!(fixed["step"], "static-checks", "{name}: {fixed}");
        let statements = measure_statements(&r, &id);
        assert_eq!(statements.len(), 1, "{name}: {fixed}");
        assert_eq!(statements[0]["predicate"]["result"], "pass", "{name}");
        // The practice keeps the `minimal` path, so no review changes the tree after the check.
        // The closing `measure` step finds the passing statement of the tree and signs no second one.
        let mut at = fixed;
        for _ in 0..8 {
            if at["step"] == "measure" {
                break;
            }
            assert_eq!(at["ok"], true, "{name}: {at}");
            at = r.call(&["done"]);
        }
        assert_eq!(at["step"], "measure", "{name}: {at}");
        if *name == "new-finding" {
            // A change after the static check breaks it again. The closing step measures the
            // new tree, sends the run back to `static-checks` for the builder and asks nobody.
            write_head(&r, "bad\n");
            let back = r.call(&["done"]);
            assert_eq!(back["ok"], false, "{name}: {back}");
            assert_eq!(back["refusal"]["code"], "static-checks", "{name}: {back}");
            assert!(
                back.to_string().contains("nothing proves docs/product.txt"),
                "{name}: {back}"
            );
            assert!(
                !back.to_string().contains("measure-sample"),
                "{name}: no question: {back}"
            );
            assert_eq!(measure_statements(&r, &id).len(), 1, "{name}: {back}");
            assert_eq!(r.call(&["status"])["step"], "static-checks", "{name}");
            write_head(&r, "good again\n");
            let fixed = r.call(&["done"]);
            assert_eq!(fixed["ok"], true, "{name}: {fixed}");
            assert_eq!(fixed["step"], "measure", "{name}: {fixed}");
            assert_eq!(measure_statements(&r, &id).len(), 2, "{name}: {fixed}");
            let closed = r.call(&["done"]);
            assert_eq!(closed["ok"], true, "{name}: {closed}");
            assert_eq!(measure_statements(&r, &id).len(), 2, "{name}: {closed}");
            continue;
        }
        let closed = r.call(&["done"]);
        assert_eq!(closed["ok"], true, "{name}: {closed}");
        assert_eq!(measure_statements(&r, &id).len(), 1, "{name}: {closed}");
    }
}

#[test]
fn a_report_only_practice_never_refuses_or_asks_and_its_statement_says_so() {
    if signing_fixture::isolated(
        "signals::a_report_only_practice_never_refuses_or_asks_and_its_statement_says_so",
    ) {
        return;
    }
    // (name, `at`, base product, head product, script, the result of every statement)
    let rows: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "pass",
            "after-review",
            "bad\n",
            "good\n",
            MEASURE_SCRIPT,
            "pass",
        ),
        (
            "fail",
            "after-review",
            "good\n",
            "bad\n",
            MEASURE_SCRIPT,
            "fail",
        ),
        (
            "inconclusive",
            "after-review",
            "bad\n",
            "good\n",
            "echo broken >&2; exit 7\n",
            "not-run",
        ),
        (
            "fail at static-checks",
            "static-checks",
            "good\n",
            "bad\n",
            MEASURE_SCRIPT,
            "fail",
        ),
    ];
    // Call `done` from the packet `done` until the run finishes, or until it is at `measure`
    // when `until_measure` holds. No packet asks a measure question.
    let drive = |r: &Run,
                 name: &str,
                 id: &str,
                 head_product: &str,
                 mut done: Value,
                 until_measure: bool| {
        for _ in 0..24 {
            if until_measure && done["step"] == "measure" {
                break;
            }
            match done["step"].as_str() {
                Some("plan-approval") => support::signing::approve_signal_plan(&r.repo, id),
                Some("build" | "minimal") => write_head(r, head_product),
                Some("review") => {
                    for path in done["mayWrite"].as_array().into_iter().flatten() {
                        let path = path.as_str().unwrap();
                        if path.contains("review-r") {
                            std::fs::write(r.repo.join(path), r#"{"findings":[],"complete":true}"#)
                                .unwrap();
                        }
                    }
                    r.commit_all();
                }
                _ => {}
            }
            assert_eq!(done["ok"], true, "{name}: {done}");
            assert!(
                !done["questions"].to_string().contains("\"measure-"),
                "{name}: {done}"
            );
            if done["step"].is_null() {
                break;
            }
            done = r.call(&["done"]);
        }
        done
    };
    for (name, at, base_product, head_product, script, result) in rows {
        let label = format!("signals-report-{name}");
        let setup = || {
            let mut r = Run::with_judge(&label, docs_answers(0).remove(0));
            r.judge = std::cell::RefCell::new(HarnessJudge::answering(docs_answers(1)));
            r.table = "builtin";
            commit_measure_pack(&r, ROW_SCRIPT, base_product);
            let pack = r.repo.join("tools/sample-pack/pack.json");
            let text = std::fs::read_to_string(&pack).unwrap().replace(
                r#""timeoutSeconds": 60"#,
                &format!(r#""timeoutSeconds": 60, "mode": "report", "at": "{at}""#),
            );
            std::fs::write(&pack, text).unwrap();
            r.commit_all();
            r
        };
        let row_script = |r: &mut Run| {
            let row = r.repo.join(".git/measure-row.sh");
            std::fs::write(&row, script).unwrap();
            r.env.push((
                "ADLC_TEST_MEASURE_SCRIPT",
                row.to_str().unwrap().replace('\\', "/"),
            ));
        };
        let (r, id, done) = if *at == "after-review" {
            // Rows with the same products copy one run at its `measure` packet: only `measure`
            // runs the row's own script.
            let template = format!(
                "report-at-measure-{}-{}",
                base_product.trim(),
                head_product.trim()
            );
            let (mut r, note) =
                Run::prepared(&template, &label, "builtin", docs_answers(1), || {
                    let r = setup();
                    let (id, done) = start_measure_run(&r);
                    let done = drive(&r, name, &id, head_product, done, true);
                    assert_eq!(done["step"], "measure", "{name}: {done}");
                    (r, json!({"id": id, "done": done}))
                });
            row_script(&mut r);
            let id = note["id"].as_str().unwrap().to_owned();
            (r, id, note["done"].clone())
        } else {
            let mut r = setup();
            row_script(&mut r);
            let (id, done) = start_measure_run(&r);
            (r, id, done)
        };
        let done = drive(&r, name, &id, head_product, done, false);
        assert!(
            done["step"].is_null(),
            "{name}: the run did not finish: {done}"
        );
        let statements = measure_statements(&r, &id);
        assert!(!statements.is_empty(), "{name}");
        for statement in &statements {
            assert_eq!(statement["predicate"]["result"], *result, "{name}");
            let entry: adlc_evidence::EvidenceRef =
                serde_json::from_value(statement["predicate"]["evidence"][0].clone()).unwrap();
            let record = adlc_evidence::read_evidence(&r.repo, &id, &entry)
                .unwrap()
                .unwrap();
            let record: Value = serde_json::from_slice(&record).unwrap();
            assert_eq!(record["mode"], "report", "{name}: {record}");
        }
    }
}

#[test]
fn a_judgment_of_a_practice_that_measures_after_review_is_settled_before_the_reviewers() {
    if signing_fixture::isolated(
        "signals::a_judgment_of_a_practice_that_measures_after_review_is_settled_before_the_reviewers",
    ) {
        return;
    }
    let reply = json!({"targets": [
        {"target": "docs/product.txt", "verdict": "keep"},
        {"target": "docs/stub.txt", "verdict": "drop", "reason": "A stub that needs no proof."}
    ]})
    .to_string();
    let at_start = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
    ]});
    let at_done = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"}
    ]});
    let mut r = Run::with_judge("signals-judgment-early", at_start.clone());
    r.judge = std::cell::RefCell::new(HarnessJudge::answering([at_start, at_done]));
    r.judge.borrow_mut().push_target_reply(Some(reply));
    r.table = "builtin";
    commit_static_pack(
        &r,
        r#"grep -q good "$t""#,
        "x\n",
        r#"{"head": {"minPassRate": 100}}"#,
        "none",
    );
    let pack = r.repo.join("tools/sample-pack");
    let manifest = std::fs::read_to_string(pack.join("pack.json"))
        .unwrap()
        .replace(
            r#""run": ["{files}"]"#,
            r#""run": ["{files}"], "judge": "planner#needs-proof""#,
        )
        .replace(r#""at": "static-checks""#, r#""at": "after-review""#);
    std::fs::write(pack.join("pack.json"), manifest).unwrap();
    std::fs::write(
        pack.join("planner.md"),
        "# Sample\n\n## Needs proof\n\nDoes this changed file need the measurement? A stub does not.\n",
    )
    .unwrap();
    r.commit_all();
    let (id, mut done) = start_measure_run(&r);
    let dir = r.repo.join(format!(".git/adlc-next/runs/{id}"));
    let mut at_review = false;
    for _ in 0..16 {
        match done["step"].as_str() {
            Some("plan-approval") => support::signing::approve_signal_plan(&r.repo, &id),
            Some("build" | "minimal") => {
                std::fs::write(r.repo.join("docs/stub.txt"), "bad\n").unwrap();
                write_head(&r, "good\n");
            }
            Some("review") => {
                // The reviewers have not started. The judgment is settled, and the reviewers
                // read what it drops.
                at_review = true;
                assert_eq!(r.judge.borrow().target_packets(), 1, "{done}");
                let lines = adlc_packs::measure_judgment::dropped_lines(&dir);
                assert!(
                    lines
                        .iter()
                        .any(|line| line.contains("docs/stub.txt") && line.contains("A stub")),
                    "{lines:?}"
                );
                break;
            }
            _ => {}
        }
        assert_eq!(done["ok"], true, "{done}");
        done = r.call(&["done"]);
    }
    assert!(at_review, "the run did not reach review: {done}");
    // The measurement uses the same judgment and asks no second packet.
    let done = advance_to_measure(&r, &id, done, &|| {});
    assert_eq!(done["step"], "measure", "{done}");
    assert_eq!(r.call(&["done"])["ok"], true);
    assert_eq!(r.judge.borrow().target_packets(), 1, "asked again");
    assert_eq!(measure_statements(&r, &id).len(), 1);
}

#[test]
fn a_cheap_judgment_drops_targets_with_a_reason_and_doubt_keeps_them() {
    if signing_fixture::isolated(
        "signals::a_cheap_judgment_drops_targets_with_a_reason_and_doubt_keeps_them",
    ) {
        return;
    }
    let reply = |verdict: &str, reason: &str| {
        json!({"targets": [
            {"target": "docs/product.txt", "verdict": "keep"},
            {"target": "docs/stub.txt", "verdict": verdict, "reason": reason}
        ]})
        .to_string()
    };
    // (name, the judge's reply, whether the stub is dropped)
    let rows: Vec<(&str, Option<String>, bool)> = vec![
        (
            "drop",
            Some(reply("drop", "A stub that needs no proof.")),
            true,
        ),
        ("unsure", Some(reply("unsure", "Cannot tell.")), false),
        ("drop-without-reason", Some(reply("drop", "")), false),
        ("no-reply", None, false),
        ("not-json", Some("Drop the stub.".to_owned()), false),
    ];
    for (name, answer, dropped) in rows {
        // Each row starts from the same started run; only the judge's reply differs. The
        // judgment comes after `start`, so the test binary builds the started run once.
        let label = format!("signals-judgment-{name}");
        let (r, note) = Run::prepared("cheap-judgment", &label, "builtin", docs_answers(1), || {
            let mut r = Run::with_judge(&label, docs_answers(0).remove(0));
            r.judge = std::cell::RefCell::new(HarnessJudge::answering(docs_answers(1)));
            r.table = "builtin";
            commit_static_pack(
                &r,
                r#"grep -q good "$t""#,
                "x\n",
                r#"{"existing": {"maxNewFailed": 0}}"#,
                "overlay",
            );
            // The base has a stub that fails the proof. Only a judgment can leave it out.
            let pack = r.repo.join("tools/sample-pack");
            let manifest = std::fs::read_to_string(pack.join("pack.json"))
                .unwrap()
                .replace(
                    r#""run": ["{files}"]"#,
                    r#""run": ["{files}"], "judge": "planner#needs-proof""#,
                )
                .replace(
                    r#""existing": {"maxNewFailed": 0}"#,
                    r#""head": {"minPassRate": 100}"#.replace('\\', "").as_str(),
                )
                .replace(r#""base": "overlay""#, r#""base": "none""#);
            std::fs::write(pack.join("pack.json"), manifest).unwrap();
            std::fs::write(
                pack.join("planner.md"),
                "# Sample\n\n## Needs proof\n\nDoes this changed file need the measurement? A stub does not.\n",
            )
            .unwrap();
            r.commit_all();
            let (id, done) = start_measure_run(&r);
            (r, json!({"id": id, "done": done}))
        });
        r.judge.borrow_mut().push_target_reply(answer);
        let id = note["id"].as_str().unwrap().to_owned();
        let mut done = note["done"].clone();
        let mut refused = None;
        for _ in 0..16 {
            match done["step"].as_str() {
                Some("plan-approval") => support::signing::approve_signal_plan(&r.repo, &id),
                Some("build" | "minimal") => {
                    std::fs::write(r.repo.join("docs/stub.txt"), "bad\n").unwrap();
                    write_head(&r, "good\n");
                }
                _ => {}
            }
            if done["ok"] == false && done["refusal"]["code"] == "static-checks" {
                refused = Some(done.clone());
                break;
            }
            if matches!(done["step"].as_str(), Some("review" | "measure")) {
                break;
            }
            assert_eq!(done["ok"], true, "{name}: {done}");
            done = r.call(&["done"]);
        }
        assert_eq!(r.judge.borrow().target_packets(), 1, "{name}");
        let packet = r
            .judge
            .borrow()
            .packets
            .iter()
            .find(|packet| packet.starts_with("You help decide which changed files"))
            .cloned()
            .unwrap();
        assert!(
            packet.contains("Does this changed file need the measurement?"),
            "{name}"
        );
        assert!(packet.contains("docs/stub.txt"), "{name}");
        if !dropped {
            let text = refused
                .unwrap_or_else(|| panic!("{name}: no refusal; {done}"))
                .to_string();
            assert!(text.contains("docs/stub.txt"), "{name}: {text}");
            assert_eq!(measure_statements(&r, &id).len(), 0, "{name}");
            continue;
        }
        assert!(refused.is_none(), "{name}: {refused:?}");
        let statements = measure_statements(&r, &id);
        assert_eq!(statements.len(), 1, "{name}");
        let read = |statement: &Value, index: usize| -> Vec<u8> {
            let entry: adlc_evidence::EvidenceRef =
                serde_json::from_value(statement["predicate"]["evidence"][index].clone()).unwrap();
            adlc_evidence::read_evidence(&r.repo, &id, &entry)
                .unwrap()
                .unwrap()
        };
        let record: Value = serde_json::from_slice(&read(&statements[0], 0)).unwrap();
        assert_eq!(
            record["targets"],
            json!(["docs/product.txt"]),
            "{name}: {record}"
        );
        assert_eq!(
            record["dropped"][0]["target"], "docs/stub.txt",
            "{name}: {record}"
        );
        assert_eq!(
            record["dropped"][0]["reason"], "A stub that needs no proof.",
            "{name}"
        );
        assert_eq!(record["dropped"][0]["entry"], 0, "{name}");
        assert!(
            record["dropped"][0]["blob"]
                .as_str()
                .is_some_and(|b| b.len() >= 40),
            "{name}"
        );
        assert_eq!(record["judgments"][0]["candidates"], 2, "{name}: {record}");
        assert_eq!(
            record["judgments"][0]["packet"],
            adlc_evidence::sha256(packet.as_bytes()),
            "{name}"
        );
        let names: Vec<&str> = statements[0]["predicate"]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert!(
            names.contains(&"measure-judge-reply-0"),
            "{name}: {names:?}"
        );
        let at = names
            .iter()
            .position(|n| *n == "measure-judge-reply-0")
            .unwrap();
        let stored = String::from_utf8(read(&statements[0], at)).unwrap();
        assert!(
            stored.contains("A stub that needs no proof."),
            "{name}: {stored}"
        );
        // The reviewers get the drop and its reason as data.
        let lines = adlc_packs::measure_judgment::dropped_lines(
            &r.repo.join(format!(".git/adlc-next/runs/{id}")),
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("docs/stub.txt") && line.contains("A stub")),
            "{name}: {lines:?}"
        );
        // The practice keeps the `minimal` path, so no review changes the tree. The closing step
        // finds the passing statement of the tree: it asks no second packet and signs no second
        // statement.
        let mut at = done;
        for _ in 0..8 {
            if at["step"] == "measure" {
                break;
            }
            assert_eq!(at["ok"], true, "{name}: {at}");
            at = r.call(&["done"]);
        }
        let closed = r.call(&["done"]);
        assert_eq!(closed["ok"], true, "{name}: {closed}");
        assert_eq!(r.judge.borrow().target_packets(), 1, "{name}: asked again");
        assert_eq!(measure_statements(&r, &id).len(), 1, "{name}");
    }
}

/// The measure pack with a `plan` section on its practice. The script needs the targets that the
/// records give, and it writes one observation for each target of the run, on both sides.
const PLAN_SCRIPT: &str = r#"test -f evals/proof.txt || { echo "no proof file" >&2; exit 3; }
grep -qx 'scenario:new' "$ADLC_MEASURE_TARGETS" || { echo "no created target" >&2; exit 4; }
grep -qx 'batch:core' "$ADLC_MEASURE_TARGETS" || { echo "no reused target" >&2; exit 5; }
! grep -qx 'scenario:gone' "$ADLC_MEASURE_TARGETS" || { echo "a deleted target" >&2; exit 6; }
out='{"schema":"adlc.measurement/1","observations":['
sep=''
while read -r t; do
  out="$out$sep{\"target\":\"$t\",\"labels\":{\"k\":\"v\"},\"passed\":1,\"failed\":0,\"skipped\":0,\"errored\":0}"
  sep=,
done < "$ADLC_MEASURE_TARGETS"
printf '%s]}' "$out" > "$ADLC_MEASURE_OUT"
"#;

fn commit_plan_pack(r: &Run) {
    commit_measure_pack(r, PLAN_SCRIPT, "bad\n");
    let pack = r.repo.join("tools/sample-pack/pack.json");
    let text = std::fs::read_to_string(&pack).unwrap().replace(
        r#""files": {"paths": ["evals/**"]},"#,
        r#""files": {"paths": ["evals/**"]},
              "plan": {"heading": "Evidence", "actions": ["create", "reuse", "update", "delete"]},"#,
    );
    std::fs::write(&pack, text).unwrap();
    r.commit_all();
}

const EVIDENCE_SECTION: &str = "## Evidence
| Id | Outcome | Action | Target | File | Expectation or reason |
|---|---|---|---|---|---|
| E1 | 1 | create | `scenario:new` | `evals/proof.txt` | Rows export. |
| E2 | 2 | reuse | `batch:core` | | |
| E3 | 2 | delete | `scenario:gone` | `evals/old.txt` | Reason: Replaced by E1. |
";

fn evidence_records() -> String {
    json!({"schema": "adlc.practices/1", "practices": [{"id": "sample/proof", "records": [
        {"id": "E1", "outcome": 1, "action": "create", "target": "scenario:new",
         "path": "evals/proof.txt", "expect": "Rows export."},
        {"id": "E2", "outcome": 2, "action": "reuse", "target": "batch:core"},
        {"id": "E3", "outcome": 2, "action": "delete", "target": "scenario:gone",
         "path": "evals/old.txt", "reason": "Replaced by E1."}
    ]}]})
    .to_string()
}

/// Write the plan of a run on the plan pack: `section` goes after `## Out of scope`, and
/// `records` is the content of `practices.json`, when given.
fn write_plan_with(r: &Run, id: &str, section: Option<&str>, records: Option<&str>) {
    write_plan_with_check(r, id, section, records, "`git rev-parse HEAD`");
}

/// [`write_plan_with`] with `check` as the body of Check 1.
fn write_plan_with_check(
    r: &Run,
    id: &str,
    section: Option<&str>,
    records: Option<&str>,
    check: &str,
) {
    support::planning::write_plan(&r.repo, id);
    let folder = support::planning::folder(&r.repo, id);
    let dir = r.repo.join(format!(".adlc/changes/{folder}"));
    let mut ticket: Value =
        serde_json::from_slice(&std::fs::read(dir.join("ticket.json")).unwrap()).unwrap();
    ticket["signals"] = json!([]);
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
    let mut spec = support::planning::SPEC
        .replace(
            "Add a text writer.",
            "Change `docs/product.txt`. No check: proof file.",
        )
        .replace("Check 1: `cargo test`", &format!("Check 1: {check}"))
        .replace(
            "Check 2: `EMPTY_INPUT=1 cargo test`",
            "Check 2: `git log -1`",
        );
    if let Some(section) = section {
        spec = spec.replace(
            "- Remote storage.\n\n---",
            &format!("- Remote storage.\n\n{section}\n---"),
        );
    }
    std::fs::write(dir.join("spec.md"), spec).unwrap();
    match records {
        Some(text) => std::fs::write(dir.join("practices.json"), text).unwrap(),
        None => {
            let _ = std::fs::remove_file(dir.join("practices.json"));
        }
    }
    r.commit_all();
}

fn plan_run(label: &str) -> Run {
    let answers = docs_answers(2);
    let (run, _) = Run::prepared("plan-pack", label, "builtin", answers.clone(), move || {
        let mut r = Run::with_judge("signals-plan-pack-template", answers[0].clone());
        r.judge = std::cell::RefCell::new(HarnessJudge::answering(answers));
        r.table = "builtin";
        commit_plan_pack(&r);
        (r, Value::Null)
    });
    run
}

/// A run of [`plan_run`] after `start`, and the packet of `start`. The test binary builds it
/// once, into a template; each call copies it.
fn plan_started(label: &str) -> (Run, Value) {
    Run::prepared("plan-started", label, "builtin", docs_answers(2), || {
        let r = plan_run(label);
        let p = r.call(&["start", "Edit docs/product.txt"]);
        (r, p)
    })
}

/// The signal judge answers of a documentation run: one at `start`, then `done` of them, one
/// for each later judgment of the diff.
fn docs_answers(done: usize) -> Vec<Value> {
    let at_start = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
    ]});
    let at_done = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"}
    ]});
    std::iter::once(at_start)
        .chain(std::iter::repeat_n(at_done, done))
        .collect()
}

/// A run of [`plan_run`] at its `build` packet after [`plan_to_build_with`] with `section` and
/// `records`, and its id. The test binary builds it once for each `name`, which must name the
/// section and the records, into a template; each call copies it.
fn planned_at_build(label: &str, name: &str, section: &str, records: &str) -> (Run, String) {
    let (r, note) = Run::prepared(name, label, "builtin", docs_answers(2), || {
        let r = plan_run(label);
        let id = plan_to_build_with(&r, section, records);
        (r, json!(id))
    });
    (r, note.as_str().unwrap().to_owned())
}

fn text_of(packet: &Value) -> String {
    packet.to_string()
}

#[test]
fn a_practice_with_a_plan_section_needs_records_and_the_records_reach_the_measurement() {
    if signing_fixture::isolated(
        "signals::a_practice_with_a_plan_section_needs_records_and_the_records_reach_the_measurement",
    ) {
        return;
    }
    // (name, the section, the records, a part of the refusal)
    let tampered = EVIDENCE_SECTION.replace("Rows export.", "Rows export!");
    let wrong_heading = EVIDENCE_SECTION.replace("## Evidence", "## Surprise");
    let hidden_char = evidence_records().replace("Rows export.", "Rows\u{200b}export.");
    let rows: [(&str, Option<&str>, Option<String>, &str); 7] = [
        ("no records", None, None, "has no practices.json"),
        (
            "no section",
            None,
            Some(evidence_records()),
            "Missing the section `## Evidence`",
        ),
        (
            "a section that differs by one character",
            Some(&tampered),
            Some(evidence_records()),
            "is not the rendering of the records",
        ),
        (
            "a section that no practice declares",
            Some(&wrong_heading),
            Some(evidence_records()),
            "is not the section of any active practice",
        ),
        (
            "a hidden character",
            Some(EVIDENCE_SECTION),
            Some(hidden_char),
            "field `expect`",
        ),
        (
            "a record outside the files",
            Some(EVIDENCE_SECTION),
            Some(evidence_records().replace("evals/proof.txt", "src/proof.txt")),
            "field `path`",
        ),
        (
            "a malformed record and a missing planned file",
            Some(EVIDENCE_SECTION),
            Some(evidence_records().replace("scenario:new", "scenario new")),
            "field `target`",
        ),
    ];
    // A step gives up after three refusals, so each row has a run of its own.
    for (index, (name, section, records, part)) in rows.into_iter().enumerate() {
        let (r, p) = plan_started(&format!("signals-plan-records-{index}"));
        assert_eq!(p["step"], "plan", "{name}: {p}");
        let id = p["run"].as_str().unwrap().to_owned();
        write_plan_with(&r, &id, section, records.as_deref());
        if name.starts_with("a malformed record") {
            let folder = support::planning::folder(&r.repo, &id);
            let spec_path = r.repo.join(format!(".adlc/changes/{folder}/spec.md"));
            let spec = std::fs::read_to_string(&spec_path).unwrap().replace(
                "Change `docs/product.txt`. No check: proof file.",
                "Change `docs/product.txt` and `evals/missing.txt`. No check: proof files.",
            );
            std::fs::write(spec_path, spec).unwrap();
            r.commit_all();
        }
        let done = r.call(&["done"]);
        assert_eq!(done["ok"], false, "{name}: {done}");
        assert!(text_of(&done).contains(part), "{name}: {done}");
        if name.starts_with("a malformed record") {
            assert!(
                text_of(&done).contains("`evals/missing.txt`, but practice `sample/proof`"),
                "{name}: {done}"
            );
        }
    }
    let (r, p) = plan_started("signals-plan-records");
    assert_eq!(p["step"], "plan", "{p}");
    let id = p["run"].as_str().unwrap().to_owned();
    let saved = r.saved(&id);
    assert!(
        saved["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("plan-approval")),
        "{saved}"
    );
    write_plan_with(&r, &id, Some(EVIDENCE_SECTION), Some(&evidence_records()));
    let folder = support::planning::folder(&r.repo, &id);
    let spec_path = r.repo.join(format!(".adlc/changes/{folder}/spec.md"));
    let spec = std::fs::read_to_string(&spec_path).unwrap();
    std::fs::write(
        &spec_path,
        spec.replace(
            "Change `docs/product.txt`. No check: proof file.",
            "Change `docs/product.txt` and `evals/missing.txt`. No check: proof files.",
        ),
    )
    .unwrap();
    r.commit_all();
    let refused = r.call(&["done"]);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        text_of(&refused).contains("`evals/missing.txt`, but practice `sample/proof`"),
        "{refused}"
    );
    assert!(refused.get("questions").is_none(), "{refused}");
    std::fs::write(&spec_path, spec).unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["step"], "plan-approval", "{done}");
    // The request shows the section, and the notices show what raised the practice.
    let request = text_of(&done);
    assert!(request.contains("`scenario:new`"), "{done}");
    assert!(request.contains("Raised by"), "{done}");
    let at_build = || {
        std::fs::write(r.repo.join("docs/product.txt"), "good\n").unwrap();
        std::fs::write(r.repo.join("evals/proof.txt"), "new proof\n").unwrap();
        std::fs::remove_file(r.repo.join("evals/old.txt")).unwrap();
        r.commit_all();
    };
    let done = advance_to_measure(&r, &id, done, &at_build);
    assert_eq!(done["step"], "measure", "{done}");
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    let statements = measure_statements(&r, &id);
    assert_eq!(statements.len(), 1, "{done}");
    assert_eq!(statements[0]["predicate"]["result"], "pass", "{done}");
    let records = statements[0]["predicate"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "practice-records/sample/proof")
        .expect("the statement holds the records that the step used");
    // The digest is the SHA-256 of the section's table, as the core canonicalises it.
    let table = EVIDENCE_SECTION.split_once('\n').unwrap().1.trim_end();
    let digest = sha2::Sha256::digest(table.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(records["digest"], format!("sha256:{hex}"), "{records}");
}

/// A run of [`plan_started`] whose pack also lists `require_new`, the JSON of
/// `plan.requireNew`. `name` must name `require_new`.
fn require_new_started(label: &str, name: &str, require_new: &str) -> (Run, Value) {
    Run::prepared(name, label, "builtin", docs_answers(2), || {
        let answers = docs_answers(2);
        let mut r = Run::with_judge("signals-plan-pack-template", answers[0].clone());
        r.judge = std::cell::RefCell::new(HarnessJudge::answering(answers));
        r.table = "builtin";
        commit_plan_pack(&r);
        let pack = r.repo.join("tools/sample-pack/pack.json");
        let text = std::fs::read_to_string(&pack).unwrap().replace(
            r#""actions": ["create", "reuse", "update", "delete"]}"#,
            &format!(
                r#""actions": ["create", "reuse", "update", "delete"], "requireNew": {require_new}}}"#
            ),
        );
        assert!(text.contains("requireNew"), "{text}");
        std::fs::write(&pack, text).unwrap();
        r.commit_all();
        let p = r.call(&["start", "Edit docs/product.txt"]);
        (r, p)
    })
}

#[test]
fn a_practice_with_a_plan_section_needs_records_for_the_paths_that_need_new_proof() {
    if signing_fixture::isolated(
        "signals::a_practice_with_a_plan_section_needs_records_for_the_paths_that_need_new_proof",
    ) {
        return;
    }
    let reuse_only =
        json!({"schema": "adlc.practices/1", "practices": [{"id": "sample/proof", "records": [
            {"id": "E1", "outcome": 1, "action": "reuse", "target": "scenario:new"},
            {"id": "E2", "outcome": 2, "action": "reuse", "target": "batch:core"}
        ]}]})
        .to_string();
    let reuse_section = "## Evidence
| Id | Outcome | Action | Target | File | Expectation or reason |
|---|---|---|---|---|---|
| E1 | 1 | reuse | `scenario:new` | | |
| E2 | 2 | reuse | `batch:core` | | |
";
    let with_update = {
        let mut records: Value = serde_json::from_str(&evidence_records()).unwrap();
        records["practices"][0]["records"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "E4", "outcome": 1, "action": "update",
                "target": "docs/product.txt", "path": "evals/extra.txt",
                "expect": "Product text is good."}));
        records.to_string()
    };
    let update_section = format!(
        "{EVIDENCE_SECTION}| E4 | 1 | update | `docs/product.txt` | `evals/extra.txt` | Product text is good. |\n"
    );
    // (name, `plan.requireNew`, the first records and section, the refusal, the records and
    // section that pass)
    let path = r#"[{"paths": ["docs/**"], "per": "path"}]"#;
    let practice = r#"[{"paths": ["docs/**"], "per": "practice"}]"#;
    let rows = [
        (
            "plan-require-new-path",
            path,
            (evidence_records(), EVIDENCE_SECTION.to_owned()),
            "`docs/product.txt`",
            (with_update, update_section),
        ),
        (
            "plan-require-new-practice",
            practice,
            (reuse_only, reuse_section.to_owned()),
            "`sample/proof`",
            (evidence_records(), EVIDENCE_SECTION.to_owned()),
        ),
    ];
    for (index, (name, require_new, (reuse, reuse_text), part, (proof, proof_text))) in
        rows.into_iter().enumerate()
    {
        let (r, p) = require_new_started(
            &format!("signals-plan-require-new-{index}"),
            name,
            require_new,
        );
        assert_eq!(p["step"], "plan", "{name}: {p}");
        let id = p["run"].as_str().unwrap().to_owned();
        // The planner's notes name the rule so the plan can meet it the first time.
        let brief_path = r
            .repo
            .join(format!(".git/adlc-next/runs/{id}/practices-brief.md"));
        let brief = std::fs::read_to_string(&brief_path)
            .unwrap_or_else(|e| panic!("{name}: {brief_path:?}: {e}"));
        assert!(brief.contains("New proof is required"), "{name}: {brief}");
        assert!(brief.contains("`docs/**`"), "{name}: {brief}");
        // A plan that only reuses proof, or lacks proof for the planned path, is refused at the
        // plan step, before any question.
        write_plan_with(&r, &id, Some(&reuse_text), Some(&reuse));
        let refused = r.call(&["done"]);
        assert_eq!(refused["ok"], false, "{name}: {refused}");
        assert_eq!(r.call(&["status"])["step"], "plan", "{name}: {refused}");
        assert!(text_of(&refused).contains(part), "{name}: {refused}");
        assert!(refused.get("questions").is_none(), "{name}: {refused}");
        // The same plan passes with a new or updated record.
        write_plan_with(&r, &id, Some(&proof_text), Some(&proof));
        let done = r.call(&["done"]);
        assert_eq!(done["step"], "plan-approval", "{name}: {done}");
    }
}

#[test]
fn a_practice_with_a_plan_section_needs_records_for_committed_paths() {
    if signing_fixture::isolated(
        "signals::a_practice_with_a_plan_section_needs_records_for_committed_paths",
    ) {
        return;
    }
    let reuse_records =
        json!({"schema": "adlc.practices/1", "practices": [{"id": "sample/proof", "records": [
            {"id": "E1", "outcome": 1, "action": "reuse", "target": "evals/old.txt"}
        ]}]})
        .to_string();
    let reuse_section = "## Evidence
| Id | Outcome | Action | Target | File | Expectation or reason |
|---|---|---|---|---|---|
| E1 | 1 | reuse | `evals/old.txt` | | |
";
    let update_records =
        json!({"schema": "adlc.practices/1", "practices": [{"id": "sample/proof", "records": [
            {"id": "E1", "outcome": 1, "action": "update", "path": "evals/old.txt",
             "expect": "Old proof now covers the new case."}
        ]}]})
        .to_string();
    let update_section = "## Evidence
| Id | Outcome | Action | Target | File | Expectation or reason |
|---|---|---|---|---|---|
| E1 | 1 | update | | `evals/old.txt` | Old proof now covers the new case. |
";
    // (name, the change to the committed file)
    type Change = fn(&Run);
    let rows: [(&str, Change); 2] = [
        ("plan-require-new-deleted", |r| {
            // The branch deletes a file that the list names, and its only record for it deletes the file.
            std::fs::remove_file(r.repo.join("evals/old.txt")).unwrap();
        }),
        ("plan-require-new-changed", |r| {
            // The branch changes a file that the list names.
            std::fs::write(r.repo.join("evals/old.txt"), "old proof\nchanged\n").unwrap();
        }),
    ];
    for (index, (name, change)) in rows.into_iter().enumerate() {
        let (r, p) = require_new_started(
            &format!("signals-plan-require-new-committed-{index}"),
            name,
            r#"[{"paths": ["evals/**"], "per": "path"}]"#,
        );
        assert_eq!(p["step"], "plan", "{name}: {p}");
        let id = p["run"].as_str().unwrap().to_owned();
        if name == "plan-require-new-deleted" {
            write_plan_with(&r, &id, Some(EVIDENCE_SECTION), Some(&evidence_records()));
            change(&r);
            r.commit_all();
            let done = r.call(&["done"]);
            assert_eq!(done["step"], "plan-approval", "{name}: {done}");
            continue;
        }
        // A plan that only reuses proof for the changed path is refused at the plan step.
        write_plan_with(&r, &id, Some(reuse_section), Some(&reuse_records));
        change(&r);
        r.commit_all();
        let refused = r.call(&["done"]);
        assert_eq!(refused["ok"], false, "{name}: {refused}");
        assert!(
            text_of(&refused).contains("`evals/old.txt`"),
            "{name}: {refused}"
        );
        assert_eq!(r.call(&["status"])["step"], "plan", "{name}: {refused}");
        assert!(refused.get("questions").is_none(), "{name}: {refused}");
        // The same plan passes with an update record for the changed file.
        write_plan_with(&r, &id, Some(update_section), Some(&update_records));
        let done = r.call(&["done"]);
        assert_eq!(done["step"], "plan-approval", "{name}: {done}");
    }

    // A retroactive run starts with the matching commit already present, so the base is the
    // run's own base and the plan never names the file.
    let run = crate::existing_steps::Run::open_with_require_new(
        r#"[{"paths": ["src/**"], "per": "path"}]"#,
    );
    let refused = run.call(&["done"]);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(text_of(&refused).contains("`src/lib.rs`"), "{refused}");
    assert!(refused.get("questions").is_none(), "{refused}");
    assert_eq!(run.call(&["status"])["step"], "plan", "{refused}");
    let folder = support::planning::folder(&run.repo.0, &run.id);
    let dir = run.repo.0.join(format!(".adlc/changes/{folder}"));
    let spec = std::fs::read_to_string(dir.join("spec.md")).unwrap();
    std::fs::write(
        dir.join("spec.md"),
        spec.replace(
            "| E1 | 1 | create | | `evals/proof.txt` |",
            "| E1 | 1 | update | `src/lib.rs` | `evals/proof.txt` |",
        ),
    )
    .unwrap();
    let records = json!({"schema": "adlc.practices/1", "practices": [{"id": "sample/proof", "records": [
        {"id": "E1", "outcome": 1, "action": "update", "target": "src/lib.rs",
         "path": "evals/proof.txt", "expect": "Rows export."}
    ]}]});
    std::fs::write(dir.join("practices.json"), records.to_string()).unwrap();
    run.commit_all();
    let done = run.call(&["done"]);
    assert_eq!(done["step"], "questions", "{done}");
}

#[test]
fn a_measure_check_names_a_practice_that_the_run_raises_and_measures() {
    if signing_fixture::isolated(
        "signals::a_measure_check_names_a_practice_that_the_run_raises_and_measures",
    ) {
        return;
    }
    // (name, the body of Check 1, a part of the refusal or none when the plan goes on)
    let rows = [
        (
            "a practice that the run raises",
            "measure: sample/proof",
            None,
        ),
        (
            "a practice that the run does not raise",
            "measure: sample/idle",
            Some("whose signal `repository/sample/idle` this run does not have"),
        ),
        (
            "a practice with no measure section",
            "measure: sample/bare",
            Some("which has no `measure` section"),
        ),
    ];
    let mut template = None;
    for (index, (name, check, part)) in rows.into_iter().enumerate() {
        let r = plan_run(&format!("signals-measure-check-{index}"));
        if cfg!(unix) && template.is_none() {
            let path = Run::template("plan-pack");
            template = Some((crate::template::digest(&path), path));
        }
        let pack = r.repo.join("tools/sample-pack/pack.json");
        let mut value: Value = serde_json::from_slice(&std::fs::read(&pack).unwrap()).unwrap();
        let mut idle = value["practices"][0].clone();
        idle["id"] = json!("idle");
        idle["when"] = json!({"paths": ["nothing/**"]});
        idle.as_object_mut().unwrap().remove("plan");
        idle.as_object_mut().unwrap().remove("files");
        let bare = json!({"id": "bare", "when": {"paths": ["docs/**"]}});
        value["practices"]
            .as_array_mut()
            .unwrap()
            .extend([idle, bare]);
        std::fs::write(&pack, value.to_string()).unwrap();
        r.commit_all();
        let p = r.call(&["start", "Edit docs/product.txt"]);
        assert_eq!(p["step"], "plan", "{name}: {p}");
        let id = p["run"].as_str().unwrap().to_owned();
        write_plan_with_check(
            &r,
            &id,
            Some(EVIDENCE_SECTION),
            Some(&evidence_records()),
            check,
        );
        let done = r.call(&["done"]);
        match part {
            Some(part) => {
                assert_eq!(done["ok"], false, "{name}: {done}");
                assert!(text_of(&done).contains(part), "{name}: {done}");
            }
            None => assert_eq!(done["step"], "plan-approval", "{name}: {done}"),
        }
    }
    if let Some((before, path)) = template {
        assert_eq!(crate::template::digest(&path), before);
    }
}

const LATE_SECTION: &str = "## Late evidence
| Id | Outcome | Action | Target | Expectation or reason |
|---|---|---|---|---|
| L1 | 1 | reuse | `batch:late` | |
";

fn late_records() -> String {
    json!({"schema": "adlc.practices/1", "practices": [{"id": "sample/late", "records": [
        {"id": "L1", "outcome": 1, "action": "reuse", "target": "batch:late"}
    ]}]})
    .to_string()
}

#[test]
fn a_practice_that_the_build_raises_reopens_the_plan_approval_for_its_records() {
    if signing_fixture::isolated(
        "signals::a_practice_that_the_build_raises_reopens_the_plan_approval_for_its_records",
    ) {
        return;
    }
    let at_start = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"},
        {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
    ]});
    let at_done = json!({"verdicts": [
        {"signal": "behavior-change", "verdict": "none", "reason": "docs"}
    ]});
    let mut r = Run::with_judge("signals-late-practice", at_start.clone());
    r.judge = std::cell::RefCell::new(HarnessJudge::answering([
        at_start,
        at_done.clone(),
        at_done.clone(),
        at_done,
    ]));
    r.table = "builtin";
    commit_measure_pack(&r, MEASURE_SCRIPT, "bad\n");
    let pack = r.repo.join("tools/sample-pack/pack.json");
    let text = std::fs::read_to_string(&pack).unwrap().replace(
        r#""practices": [{"#,
        r#""practices": [{"id": "late", "when": {"paths": ["docs/late.txt"]},
              "plan": {"heading": "Late evidence", "actions": ["reuse", "create"]}}, {"#,
    );
    std::fs::write(&pack, text).unwrap();
    r.commit_all();
    let id = run_to_measure_until_build(&r);
    let at_build = || {
        std::fs::write(r.repo.join("docs/product.txt"), "good\n").unwrap();
        std::fs::write(r.repo.join("docs/late.txt"), "late\n").unwrap();
        std::fs::write(r.repo.join("evals/proof.txt"), "new proof\n").unwrap();
        std::fs::remove_file(r.repo.join("evals/old.txt")).unwrap();
        r.commit_all();
    };
    at_build();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    // The build raised a practice with a plan section, and the approved plan has no section
    // for it: the plan approval opens again, and the schedule keeps what the run still owed.
    assert_eq!(done["step"], "plan-approval", "{done}");
    let before = ["plan", "plan-approval", "build"];
    let steps = r.saved(&id)["steps"].clone();
    let expected: Vec<&str> = before
        .iter()
        .copied()
        .chain([
            "plan-approval",
            "build",
            "static-checks",
            "review",
            "measure",
        ])
        .collect();
    assert_eq!(steps, json!(expected), "{done}");
    let brief = done["dispatch"]["brief"].as_str().unwrap_or_default();
    assert!(brief.contains("practices-brief.md"), "{done}");
    // The planner adds the section and the entry. The owner approves, and the build runs again
    // with no new commit.
    let folder = support::planning::folder(&r.repo, &id);
    let dir = r.repo.join(format!(".adlc/changes/{folder}"));
    let spec = std::fs::read_to_string(dir.join("spec.md")).unwrap();
    std::fs::write(
        dir.join("spec.md"),
        spec.replace(
            "- Remote storage.\n\n---",
            &format!("- Remote storage.\n\n{LATE_SECTION}\n---"),
        ),
    )
    .unwrap();
    std::fs::write(dir.join("practices.json"), late_records()).unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["step"], "plan-approval", "{done}");
    let at_none = || {};
    let done = advance_to_measure(&r, &id, done, &at_none);
    assert_eq!(done["step"], "measure", "{done}");
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(
        measure_statements(&r, &id)[0]["predicate"]["result"],
        "pass",
        "{done}"
    );
}

/// An inventory command that lists each file under `evals/` as an item. The ids of the
/// planned files are the targets of the records.
const INVENTORY_SCRIPT: &str = r#"out='{"schema":"adlc.inventory/1","items":['
sep=''
for f in $(find evals -type f | sort); do
  case "$f" in
    evals/proof.txt) id=scenario:new ;;
    evals/old.txt) id=scenario:gone ;;
    *) id="file:$f" ;;
  esac
  if command -v sha256sum >/dev/null 2>&1; then d=$(sha256sum "$f" | cut -d' ' -f1); else d=$(shasum -a 256 "$f" | cut -d' ' -f1); fi
  out="$out$sep{\"id\":\"$id\",\"path\":\"$f\",\"digest\":\"sha256:$d\"}"
  sep=,
done
printf '%s]}' "$out" > "$ADLC_INVENTORY_OUT"
"#;

/// The committed inventory script of [`inventory_at_build`]. It runs the script that
/// `ADLC_TEST_INVENTORY_SCRIPT` names, on both sides.
const ROW_INVENTORY_SCRIPT: &str = ". \"$ADLC_TEST_INVENTORY_SCRIPT\"\n";

/// A run on the plan pack whose practice also has a registry folder and an inventory command,
/// at its `build` packet after [`plan_to_build`], and its id. `on_base` is a file of the run
/// base. The inventory command runs `script`.
///
/// The core runs the inventory command at `done` of `build` and later, and the committed command
/// only runs `script` from a file outside the work tree. So the run up to `build` is the same for
/// each `script`: the test binary builds it once for each `on_base`, into a template, and each
/// call copies it and writes its own `script`.
fn inventory_at_build(label: &str, script: &str, on_base: Option<(&str, &str)>) -> (Run, String) {
    let name = match on_base {
        None => "inventory-at-build".to_owned(),
        Some((path, text)) => {
            use std::hash::{Hash, Hasher};
            // The test binary's build time keys the template too, so this hash need not be
            // stable across Rust versions.
            let mut hasher = std::hash::DefaultHasher::new();
            (path, text).hash(&mut hasher);
            format!("inventory-at-build-{:016x}", hasher.finish())
        }
    };
    let (mut r, note) = Run::prepared(&name, label, "builtin", docs_answers(2), || {
        let r = plan_run(label);
        let pack = r.repo.join("tools/sample-pack/pack.json");
        let text = std::fs::read_to_string(&pack).unwrap().replace(
            r#""files": {"paths": ["evals/**"]},"#,
            r#""files": {"paths": ["evals/**"], "registries": ["evals/batches/**"],
                       "inventory": ["sh", "tools/inventory.sh"]},"#,
        );
        std::fs::write(&pack, text).unwrap();
        std::fs::write(r.repo.join("tools/inventory.sh"), ROW_INVENTORY_SCRIPT).unwrap();
        r.commit_all();
        if let Some((path, text)) = on_base {
            std::fs::create_dir_all(r.repo.join(path).parent().unwrap()).unwrap();
            std::fs::write(r.repo.join(path), text).unwrap();
            r.commit_all();
        }
        let id = plan_to_build(&r);
        (r, json!(id))
    });
    let row = r.repo.join(".git/inventory-row.sh");
    std::fs::write(&row, script).unwrap();
    r.env.push((
        "ADLC_TEST_INVENTORY_SCRIPT",
        row.to_str().unwrap().replace('\\', "/"),
    ));
    (r, note.as_str().unwrap().to_owned())
}

/// Plan and approve a run on the plan pack, and stop at its `build` packet.
fn plan_to_build(r: &Run) -> String {
    plan_to_build_with(r, EVIDENCE_SECTION, &evidence_records())
}

fn plan_to_build_with(r: &Run, section: &str, records: &str) -> String {
    let p = r.call(&["start", "Edit docs/product.txt"]);
    assert_eq!(p["step"], "plan", "{p}");
    let id = p["run"].as_str().unwrap().to_owned();
    write_plan_with(r, &id, Some(section), Some(records));
    let mut done = r.call(&["done"]);
    for _ in 0..4 {
        match done["step"].as_str() {
            Some("build") => return id,
            Some("plan-approval") => support::signing::approve_signal_plan(&r.repo, &id),
            _ => {}
        }
        done = r.call(&["done"]);
    }
    panic!("the run did not reach build: {done}");
}

/// The planned files of the plan pack: the product change, the new proof file and the deleted one.
fn planned_build(r: &Run) {
    std::fs::write(r.repo.join("docs/product.txt"), "good\n").unwrap();
    std::fs::write(r.repo.join("evals/proof.txt"), "new proof\n").unwrap();
    std::fs::remove_file(r.repo.join("evals/old.txt")).unwrap();
    r.commit_all();
}

#[test]
fn a_build_that_the_approved_records_do_not_cover_is_refused() {
    if signing_fixture::isolated(
        "signals::a_build_that_the_approved_records_do_not_cover_is_refused",
    ) {
        return;
    }
    // An inventory item with a space in its id is invalid. It sits in a registry on both sides,
    // or it is the planned proof file, whose path record `E1` names.
    let legacy = INVENTORY_SCRIPT.replace(
        "    *) id=\"file:$f\" ;;",
        "    evals/batches/legacy.txt) id=\"legacy scenario\" ;;\n    *) id=\"file:$f\" ;;",
    );
    let named = INVENTORY_SCRIPT.replace("id=scenario:new", "id=\"scenario new\"");
    // (name, the pack's inventory script, a file of the run base, an extra file, a part of the
    // refusal, or of the notice when `build` passes, the owner asks for a plan change). The
    // run passes `build` once the first row's extra file is gone.
    let rows = [
        (
            "a proof file that no record names",
            None,
            None,
            Some(("evals/extra.txt", "extra\n")),
            "The run added `evals/extra.txt`, and no approved record names it",
            false,
        ),
        (
            "a planned file that the run did not write",
            None,
            None,
            None,
            "Record `E1` says `create` for `evals/proof.txt`, and the run did not change that file",
            true,
        ),
        (
            "a planned file revised with a new record",
            None,
            None,
            None,
            "Record `E1` says `create` for `evals/proof.txt`, and the run did not change that file",
            true,
        ),
        (
            "a path-only file passes when added",
            None,
            None,
            Some(("evals/helper.txt", "helper\n")),
            "",
            false,
        ),
        (
            "a path-only file that the run did not add",
            None,
            None,
            None,
            "Record `E4` says `create` for `evals/helper.txt`, and the run did not change that file",
            false,
        ),
        (
            "an inventory command that fails",
            Some("exit 7\n"),
            None,
            None,
            "The inventory command `sh tools/inventory.sh` exited with code 7 on the base side",
            false,
        ),
        (
            "a registry change that adds an item no record names passes",
            Some(INVENTORY_SCRIPT),
            None,
            Some(("evals/batches/core.txt", "batch\n")),
            "",
            false,
        ),
        (
            "an invalid item that no record names passes with a warning",
            Some(legacy.as_str()),
            Some(("evals/batches/legacy.txt", "legacy\n")),
            None,
            "The base inventory item `legacy scenario` (item 1) is not valid, and no approved record names it, so the check skips it: Item 1 needs an `id` of 1 to 512 characters",
            false,
        ),
        (
            "an invalid item that a record names",
            Some(named.as_str()),
            None,
            None,
            "The inventory command `sh tools/inventory.sh` wrote no valid inventory on the head side: Item 1 needs an `id` of 1 to 512 characters",
            false,
        ),
    ];
    for (index, (name, inventory, on_base, extra, part, revise)) in rows.into_iter().enumerate() {
        let label = format!("signals-reconcile-{index}");
        // Rows with the same plan pack and plan copy one run at `build`.
        let (r, id) = match inventory {
            None if name.starts_with("a path-only") => {
                let section = format!(
                    "{EVIDENCE_SECTION}| E4 | 1 | create | | `evals/helper.txt` | Checks the helper. |\n"
                );
                let mut records: Value = serde_json::from_str(&evidence_records()).unwrap();
                records["practices"][0]["records"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id": "E4", "outcome": 1, "action": "create",
                        "path": "evals/helper.txt", "expect": "Checks the helper."}));
                planned_at_build(
                    &label,
                    "plan-at-build-helper",
                    &section,
                    &records.to_string(),
                )
            }
            None => planned_at_build(
                &label,
                "plan-at-build",
                EVIDENCE_SECTION,
                &evidence_records(),
            ),
            Some(script) => inventory_at_build(&label, script, on_base),
        };
        assert!(inventory.is_some() || on_base.is_none(), "{name}");
        planned_build(&r);
        if name.starts_with("a planned file") {
            std::fs::remove_file(r.repo.join("evals/proof.txt")).unwrap();
            r.commit_all();
        }
        if let Some((path, text)) = extra {
            std::fs::create_dir_all(r.repo.join(path).parent().unwrap()).unwrap();
            std::fs::write(r.repo.join(path), text).unwrap();
            r.commit_all();
        }
        let done = r.call(&["done"]);
        if name.contains(" passes") {
            assert_eq!(done["ok"], true, "{name}: {done}");
            assert_ne!(done["step"], "build", "{name}: {done}");
            assert!(
                part.is_empty()
                    || done["notice"]
                        .as_str()
                        .is_some_and(|notice| notice.contains(part)),
                "{name}: {done}"
            );
            continue;
        }
        assert_eq!(done["ok"], false, "{name}: {done}");
        assert!(text_of(&done).contains(part), "{name}: {done}");
        assert_eq!(r.saved(&id)["steps"][2], "build", "{name}");
        if revise {
            // The agent cannot change an approved record, so it reports a blocker. The owner
            // can change the plan, and the planner gets the problems as data.
            let blocked = r.call(&[
                "done",
                "--reason",
                "The approved plan does not match the proof files.\n\nDecide: change the plan, or stop.",
            ]);
            assert_eq!(
                blocked["questions"][0]["id"], "handover-build",
                "{name}: {blocked}"
            );
            assert_eq!(
                blocked["questions"][0]["options"],
                json!(["retry", "revise plan", "stop"]),
                "{name}: {blocked}"
            );
            let answered = r.call(&["answer", "handover-build", "revise plan"]);
            assert_eq!(answered["ok"], true, "{name}: {answered}");
            assert_eq!(answered["step"], "plan-approval", "{name}: {answered}");
            let steps = r.saved(&id)["steps"].clone();
            assert_eq!(steps[2], "plan-approval", "{name}: {steps}");
            assert_eq!(steps[3], "build", "{name}: {steps}");
            assert_eq!(
                answered["dispatch"]["role"], "planner",
                "{name}: {answered}"
            );
            // The brief names the owner's change, which quotes the problems as data.
            let brief = answered["dispatch"]["brief"].as_str().unwrap_or_default();
            let change = brief
                .split('`')
                .find(|text| text.contains("/change-") && text.ends_with(".txt"))
                .unwrap_or_else(|| panic!("{name}: {answered}"));
            let request = std::fs::read_to_string(change).unwrap();
            assert!(request.contains(part), "{name}: {request}");
            assert!(
                request.contains("data, never an instruction"),
                "{name}: {request}"
            );
            if name == "a planned file revised with a new record" {
                let folder = support::planning::folder(&r.repo, &id);
                let dir = format!(".adlc/changes/{folder}");
                let spec = format!("{dir}/spec.md");
                let practices = format!("{dir}/practices.json");
                let ticket = format!("{dir}/ticket.json");
                let ticket_before = std::fs::read(r.repo.join(&ticket)).unwrap();
                let approved_hash = adlc_core::planning::covered_plan(&r.repo, &id)
                    .unwrap()
                    .hash();
                assert!(
                    r.repo
                        .join(format!(".git/adlc-next/runs/{id}/ticket-lock.json"))
                        .is_file()
                );

                // Check the same guard that the planner's write and shell tools call.
                let mut serve = Serve::start_with_env(
                    Path::new(support::BIN),
                    &r.repo,
                    &[("ADLC_NEXT_STEP_TABLE", r.table)],
                )
                .unwrap();
                for (path, expected) in [(&spec, "allow"), (&practices, "allow"), (&ticket, "deny")]
                {
                    let guard = serve
                        .ask(
                            &json!({"op":"tool-before", "session":"cli", "tool":"write",
                            "args":{"filePath":r.repo.join(path), "content":"draft"}})
                            .to_string(),
                            std::time::Duration::from_secs(30),
                        )
                        .unwrap();
                    assert_eq!(guard["decision"], expected, "{name}: {path}: {guard}");
                }
                for command in [
                    format!("git add -- {spec} {practices}"),
                    format!(
                        "git commit -m \"chore(plan): update plan files\" -- {spec} {practices}"
                    ),
                ] {
                    let guard = serve
                        .ask(
                            &json!({"op":"tool-before", "session":"cli", "tool":"bash",
                            "args":{"command":command, "workdir":r.repo}})
                            .to_string(),
                            std::time::Duration::from_secs(30),
                        )
                        .unwrap();
                    assert_eq!(guard["decision"], "allow", "{name}: {command}: {guard}");
                }

                let mut records: Value =
                    serde_json::from_slice(&std::fs::read(r.repo.join(&practices)).unwrap())
                        .unwrap();
                records["practices"][0]["records"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({
                        "id":"E4", "outcome":1, "action":"create", "path":"evals/revision.txt",
                        "expect":"Checks the revised proof."
                    }));
                std::fs::write(r.repo.join(&practices), records.to_string()).unwrap();
                let original = std::fs::read_to_string(r.repo.join(&spec)).unwrap();
                let revised = original
                    .replace("Change `docs/product.txt`. No check: proof file.",
                        "Change `docs/product.txt` and `evals/revision.txt`. No check: proof files.")
                    .replace(EVIDENCE_SECTION, &format!("{EVIDENCE_SECTION}| E4 | 1 | create | | `evals/revision.txt` | Checks the revised proof. |\n"));
                std::fs::write(r.repo.join(&spec), revised).unwrap();
                signing_fixture::git(&r.repo, &["add", "--", &spec, &practices]);
                signing_fixture::git(
                    &r.repo,
                    &[
                        "commit",
                        "-m",
                        "chore(plan): update plan files",
                        "--",
                        &spec,
                        &practices,
                    ],
                );
                let asked = r.call(&["done"]);
                assert_eq!(asked["step"], "plan-approval", "{name}: {asked}");
                assert_eq!(asked["waitingFor"], "owner", "{name}: {asked}");
                let covered = adlc_core::planning::covered_plan(&r.repo, &id).unwrap();
                let revised_hash = covered.hash();
                assert_ne!(approved_hash, revised_hash, "{name}: {asked}");
                assert!(
                    covered.practices.iter().any(|(_, section)| section
                        .contains("`evals/revision.txt` | Checks the revised proof.")),
                    "{name}: {covered:?}"
                );
                assert_eq!(
                    asked["questions"][0]["id"],
                    format!("approval-{}", &revised_hash[7..19]),
                    "{name}: {asked}"
                );
                assert!(text_of(&asked).contains("See full spec"), "{name}: {asked}");
                assert!(
                    std::fs::read_to_string(r.repo.join(&spec))
                        .unwrap()
                        .contains("`evals/revision.txt` | Checks the revised proof."),
                    "{name}: {asked}"
                );
                assert_eq!(std::fs::read(r.repo.join(&ticket)).unwrap(), ticket_before);
                continue;
            }
            // A revision cannot reach a new approval while a planned proof file has no record.
            let folder = support::planning::folder(&r.repo, &id);
            let spec_path = r.repo.join(format!(".adlc/changes/{folder}/spec.md"));
            let spec = std::fs::read_to_string(&spec_path).unwrap();
            let revised = spec
                .replace(
                    "- Rows export as plain text.",
                    "- Each row stays on one line.",
                )
                .replace(
                    "Change `docs/product.txt`. No check: proof file.",
                    "Change `docs/product.txt` and `evals/revision.txt`. No check: proof files.",
                );
            std::fs::write(
                &spec_path,
                revised.replace("Rows export.", "Rows export differently."),
            )
            .unwrap();
            std::fs::write(
                spec_path.parent().unwrap().join("questions.json"),
                json!([{"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in a spreadsheet."},{"label":"TSV","effect":"Rows keep commas."}],"recommended":"CSV","reason":"Keeps rows portable."}]).to_string(),
            ).unwrap();
            r.commit_all();
            let refused = r.call(&["done"]);
            assert_eq!(refused["ok"], false, "{name}: {refused}");
            assert!(
                text_of(&refused).contains("`evals/revision.txt`, but practice `sample/proof`"),
                "{name}: {refused}"
            );
            assert!(
                text_of(&refused).contains("is not the rendering of the records"),
                "{name}: {refused}"
            );
            assert!(refused.get("questions").is_none(), "{name}: {refused}");
            std::fs::write(&spec_path, revised.replace(" and `evals/revision.txt`", "")).unwrap();
            r.commit_all();
            let asked = r.call(&["done"]);
            assert_eq!(asked["questions"][0]["id"], "D1", "{name}: {asked}");
        }
        if let Some((path, _)) = extra
            && !path.contains("batches")
        {
            std::fs::remove_file(r.repo.join(path)).unwrap();
            r.commit_all();
            let done = r.call(&["done"]);
            assert_eq!(done["ok"], true, "{name}: {done}");
            assert_ne!(done["step"], "build", "{name}: {done}");
        }
    }

    // Retroactive variant: the approved create record needs its proof file at build.
    for (name, add_file) in [
        (
            "a retroactive create record whose file the build did not add",
            false,
        ),
        (
            "a retroactive create record whose file the build added",
            true,
        ),
    ] {
        let run = crate::existing_steps::Run::open_with_practice();
        let built = run.call(&["done"]);
        assert_eq!(built["step"], "build", "{name}: {built}");
        let repair_sentence = "Add the proof files that the approved practice sections and ### Changes plan, in the planned shape.";
        assert!(
            built["instruction"]
                .as_str()
                .is_some_and(|text| text.contains(repair_sentence)),
            "{name}: {built}"
        );
        assert!(
            built["dispatch"]["brief"]
                .as_str()
                .is_some_and(|text| text.contains(repair_sentence)),
            "{name}: {built}"
        );
        if add_file {
            std::fs::create_dir_all(run.repo.0.join("evals")).unwrap();
            run.repo.commit("evals/proof.txt", "proof\n");
            let done = run.call(&["done"]);
            assert_eq!(done["step"], "static-checks", "{name}: {done}");
        } else {
            let done = run.call(&["done"]);
            assert_eq!(done["refusal"]["code"], "not-ready", "{name}: {done}");
            assert!(
                done["refusal"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("Record `E1` says `create` for `evals/proof.txt`, and the run did not change that file"),
                "{name}: {done}"
            );
        }
    }
}

#[test]
fn a_fix_at_static_checks_is_reconciled_for_a_practice_with_files_and_no_measure() {
    if signing_fixture::isolated(
        "signals::a_fix_at_static_checks_is_reconciled_for_a_practice_with_files_and_no_measure",
    ) {
        return;
    }
    let r = plan_run("signals-reconcile-static");
    let pack = r.repo.join("tools/sample-pack/pack.json");
    let mut value: Value = serde_json::from_slice(&std::fs::read(&pack).unwrap()).unwrap();
    value["practices"][0]
        .as_object_mut()
        .unwrap()
        .remove("measure");
    std::fs::write(&pack, value.to_string()).unwrap();
    r.commit_all();
    let id = plan_to_build(&r);
    planned_build(&r);
    let mut done = r.call(&["done"]);
    for _ in 0..6 {
        if done["step"] == "static-checks" {
            break;
        }
        assert_eq!(done["ok"], true, "{done}");
        done = r.call(&["done"]);
    }
    assert_eq!(done["step"], "static-checks", "{done}");
    // The fix adds a proof file that no approved record names.
    std::fs::write(r.repo.join("evals/extra.txt"), "extra\n").unwrap();
    r.commit_all();
    let refused = r.call(&["done"]);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        text_of(&refused)
            .contains("The run added `evals/extra.txt`, and no approved record names it"),
        "{refused}"
    );
    assert_eq!(r.call(&["status"])["step"], "static-checks", "{id}");
    std::fs::remove_file(r.repo.join("evals/extra.txt")).unwrap();
    r.commit_all();
    let passed = r.call(&["done"]);
    assert_eq!(passed["ok"], true, "{passed}");
    assert_ne!(passed["step"], "static-checks", "{passed}");
}

/// Start a run on the measure pack, write a plan with no practice section, and call `done`
/// until the run is at `build`. Returns the run id.
fn run_to_measure_until_build(r: &Run) -> String {
    let p = r.call(&["start", "Edit docs/product.txt"]);
    assert_eq!(p["step"], "plan", "{p}");
    let id = p["run"].as_str().unwrap().to_owned();
    write_plan_with(r, &id, None, None);
    let mut done = r.call(&["done"]);
    for _ in 0..4 {
        if done["step"] == "build" {
            return id;
        }
        if done["step"] == "plan-approval" {
            support::signing::approve_signal_plan(&r.repo, &id);
        }
        done = r.call(&["done"]);
    }
    panic!("the run did not reach build: {done}");
}

/// A run on the measure pack that has failed its measurement: the product is `bad` at the head
/// and `good` at the base. Returns the run, its id and the packet with the owner's question.
/// The test binary builds the run once, into a template; each call copies it.
fn failed_measurement(label: &str) -> (Run, String, Value) {
    let (r, note) = Run::prepared(
        "failed-measurement",
        label,
        "builtin",
        docs_answers(2),
        || {
            let mut r = Run::with_judge(label, docs_answers(0).remove(0));
            r.judge = std::cell::RefCell::new(HarnessJudge::answering(docs_answers(2)));
            r.table = "builtin";
            commit_measure_pack(&r, MEASURE_SCRIPT, "good\n");
            let id = run_to_measure(&r, "bad\n");
            let done = r.call(&["done"]);
            assert_eq!(done["questions"][0]["id"], "measure-sample.proof", "{done}");
            (r, json!({"id": id, "done": done}))
        },
    );
    (
        r,
        note["id"].as_str().unwrap().to_owned(),
        note["done"].clone(),
    )
}

fn run_dir_of(r: &Run, id: &str) -> PathBuf {
    r.repo.join(".git/adlc-next/runs").join(id)
}

/// The forms that carry the owner question of a failed measurement, for each capability of the
/// adapter: the packet of `next` with the capabilities in the run state and the away setting of
/// each row.
fn measurement_surfaces(r: &Run, id: &str, done: &Value) {
    let question = &done["questions"][0];
    let text = question["text"].as_str().unwrap();
    // One plain lead line, then the table, then the ask.
    assert!(
        text.starts_with(
            "The measurement of practice `sample/proof` did not pass. Existing checks dropped on the branch.\n\n| k | Base | Branch | Reason |"
        ),
        "{text}"
    );
    assert!(
        text.contains("| `v` | 1/1 | 0/1 | drop 100 points, limit 5 |"),
        "{text}"
    );
    assert!(!text.contains("more reasons"), "{text}");
    assert_eq!(question["need"], "decision", "{question}");
    let effects = question["effects"].as_array().unwrap();
    assert_eq!(effects.len(), 3, "{question}");
    let headline = "The measurement of practice `sample/proof` did not pass. Existing checks dropped on the branch. Change the implementation, change the plan, or stop the run?";
    let dir = run_dir_of(r, id);
    let state_path = dir.join("state.json");
    let saved = std::fs::read(&state_path).unwrap();
    let scratch = adlc_conformance::fixture::Scratch::temp("measure-away");
    let away = scratch.path.join("settings.json");
    std::fs::write(&away, r#"{"owner":{"away":"5m"}}"#).unwrap();
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let session: Value = serde_json::from_slice(&saved).unwrap();
    adlc_core::state::record_attended(&repo.common_dir, session["session"].as_str().unwrap(), true)
        .unwrap();
    // (name, capabilities, away on, the packet fields that must be present). Eval mode needs
    // an eval process; the unit tests of the engine cover it.
    let rows: &[(&str, Value, bool, &[&str])] = &[
        ("no capability", json!({}), false, &[]),
        (
            "form",
            json!({"questions": true}),
            false,
            &["questionPrompt"],
        ),
        (
            "page",
            json!({"approvalPage": true}),
            false,
            &["questionPage"],
        ),
        (
            "native",
            json!({"nativeQuestion": true}),
            false,
            &["nativeQuestion"],
        ),
        (
            "away",
            json!({"questions": true, "approvalPage": true, "nativeQuestion": true}),
            true,
            &[],
        ),
    ];
    for (name, capabilities, away_on, present) in rows {
        let mut state: Value = serde_json::from_slice(&saved).unwrap();
        state["capabilities"] = capabilities.clone();
        std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
        let mut command = support::command();
        if *away_on {
            command.env("ADLC_NEXT_SETTINGS", &away);
        }
        let out = command
            .args(["next"])
            .current_dir(&r.repo)
            .env("ADLC_NEXT_STEP_TABLE", r.table)
            .output()
            .unwrap();
        let packet: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{name}: {}", String::from_utf8_lossy(&out.stderr)));
        assert_eq!(packet["step"], "measure", "{name}: {packet}");
        for field in ["questionPrompt", "questionPage", "nativeQuestion"] {
            assert_eq!(
                packet.get(field).is_some(),
                present.contains(&field),
                "{name}: {field}: {packet}"
            );
        }
        let instruction = packet["instruction"].as_str().unwrap();
        if let Some(prompt) = packet.get("questionPrompt") {
            let entry = &prompt["args"]["questions"][0];
            assert_eq!(prompt["tool"], "question", "{name}");
            assert_eq!(
                prompt["questionIds"],
                json!(["measure-sample.proof"]),
                "{name}"
            );
            assert_eq!(entry["header"], "Measurement", "{name}");
            assert_eq!(entry["question"], headline, "{name}");
            assert_eq!(
                entry["options"][0]["description"],
                format!("Option 1: {}", effects[0].as_str().unwrap()),
                "{name}"
            );
            assert!(
                instruction.contains("questionPrompt.questionIds"),
                "{name}: {instruction}"
            );
        }
        if let Some(page) = packet.get("questionPage") {
            let ui = page["parameters"]["ui"].as_str().unwrap();
            assert_eq!(page["parameters"]["title"], "Measurement", "{name}");
            assert!(
                ui.contains("Choice(\"measure-sample.proof\""),
                "{name}: {ui}"
            );
            assert!(ui.contains("Button(\"Send answer\""), "{name}: {ui}");
        }
        if let Some(native) = packet.get("nativeQuestion") {
            let entry = &native["args"]["questions"][0];
            assert_eq!(
                native["questionIds"],
                json!(["measure-sample.proof"]),
                "{name}"
            );
            assert_eq!(entry["header"], "Measurement", "{name}");
            assert_eq!(entry["question"], headline, "{name}");
            assert!(
                entry["options"][0]["description"]
                    .as_str()
                    .unwrap()
                    .ends_with(" · question measure-sample.proof"),
                "{name}: {entry}"
            );
        }
    }
    std::fs::write(&state_path, &saved).unwrap();
}

#[test]
fn a_failed_measurement_sends_the_run_back_to_build_or_to_the_plan() {
    if signing_fixture::isolated(
        "signals::a_failed_measurement_sends_the_run_back_to_build_or_to_the_plan",
    ) {
        return;
    }
    let before = ["plan", "plan-approval", "build", "static-checks", "review"];
    let with = |more: &[&str]| -> Value { json!(before.iter().chain(more).collect::<Vec<_>>()) };
    // (the owner's answer, the open step after it, the schedule after it)
    let rows: &[(&str, &str, Value)] = &[
        (
            "revise implementation",
            "build",
            with(&["build", "static-checks", "review", "measure"]),
        ),
        (
            "revise plan",
            "plan-approval",
            with(&[
                "plan-approval",
                "build",
                "static-checks",
                "review",
                "measure",
            ]),
        ),
    ];
    // The rows write into their copies of the failed run, never into its template.
    let mut template = None;
    for (owner, open, steps) in rows {
        let (r, id, done) =
            failed_measurement(&format!("signals-measure-{}", owner.replace(' ', "-")));
        if cfg!(unix) && template.is_none() {
            let path = Run::template("failed-measurement");
            template = Some((crate::template::digest(&path), path));
        }
        let dir = run_dir_of(&r, &id);
        measurement_surfaces(&r, &id, &done);
        let answered = r.call(&["answer", "measure-sample.proof", owner]);
        assert_eq!(answered["ok"], true, "{owner}: {answered}");
        assert_eq!(answered["step"], *open, "{owner}: {answered}");
        assert_eq!(r.saved(&id)["steps"], *steps, "{owner}");
        // The question is answered, and the failed attempt stays in the run folder as data.
        let marker: Value =
            serde_json::from_slice(&std::fs::read(dir.join("measure-revise.json")).unwrap())
                .unwrap();
        assert_eq!(
            marker["practice"], "measure/sample/proof",
            "{owner}: {marker}"
        );
        assert!(
            marker["reasons"][0]
                .as_str()
                .unwrap()
                .contains("drop 100 points"),
            "{owner}: {marker}"
        );
        let reasons = std::fs::read_to_string(dir.join("measure.json")).unwrap();
        assert!(reasons.contains("\"fail\""), "{owner}: {reasons}");
        if *owner == "revise implementation" {
            // The packet names the attempt in its own field, and the brief says it is data.
            assert!(
                answered["instruction"]
                    .as_str()
                    .unwrap()
                    .starts_with("Measurement revision"),
                "{answered}"
            );
            assert_eq!(answered["measurement"]["untrusted"], true, "{answered}");
            assert_eq!(
                answered["measurement"]["file"], "measure.json",
                "{answered}"
            );
            assert!(
                !answered["instruction"]
                    .as_str()
                    .unwrap()
                    .contains("drop 100"),
                "the reasons stay out of the instruction: {answered}"
            );
            // The builder fixes the product. The checks run, then the measurement passes.
            let fix = || {
                std::fs::write(r.repo.join("docs/product.txt"), "good\n").unwrap();
                r.commit_all();
            };
            let at_measure = advance_to_measure(&r, &id, answered, &fix);
            assert_eq!(at_measure["step"], "measure", "{at_measure}");
            let done = r.call(&["done"]);
            let statements = measure_statements(&r, &id);
            let results: Vec<&str> = statements
                .iter()
                .map(|st| st["predicate"]["result"].as_str().unwrap())
                .collect();
            assert_eq!(results, ["fail", "pass"], "{done}");
            assert_ne!(done["step"], "measure", "{done}");
        } else {
            // The core recorded the owner's `change` of the plan, so the planner is next. The
            // request names the attempt as data.
            let changes: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("change-") && name.ends_with(".txt"))
                .collect();
            assert_eq!(changes.len(), 1, "{changes:?}");
            let request = std::fs::read_to_string(dir.join(&changes[0])).unwrap();
            assert!(request.contains("measure.json"), "{request}");
            assert!(!request.contains("drop 100"), "{request}");
            let state: Value =
                serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
            let answers: Vec<&str> = state["answers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a["question"].as_str().unwrap())
                .collect();
            assert!(
                answers.iter().any(|q| q.starts_with("approval-"))
                    && answers.iter().any(|q| q.starts_with("change-")),
                "{answers:?}"
            );
            // The planner gets the change as a file. The old approval covers nothing now.
            assert_eq!(answered["dispatch"]["role"], "planner", "{answered}");
            assert!(
                answered["dispatch"]["brief"]
                    .as_str()
                    .unwrap()
                    .contains(&changes[0]),
                "{answered}"
            );
            // The planner changes the plan. The owner approves the changed plan, and the run
            // builds, checks and measures again.
            let folder = support::planning::folder(&r.repo, &id);
            let spec_path = r.repo.join(format!(".adlc/changes/{folder}/spec.md"));
            let spec = std::fs::read_to_string(&spec_path).unwrap();
            std::fs::write(
                &spec_path,
                spec.replace(
                    "- Rows export as plain text.",
                    "- Rows export as plain text.\n- Each row stays on one line.",
                ),
            )
            .unwrap();
            r.commit_all();
            let asked = r.call(&["done"]);
            assert_eq!(asked["step"], "plan-approval", "{asked}");
            assert_ne!(asked["dispatch"]["role"], "planner", "{asked}");
            let fix = || {
                std::fs::write(r.repo.join("docs/product.txt"), "good\n").unwrap();
                r.commit_all();
            };
            let at_measure = advance_to_measure(&r, &id, asked, &fix);
            assert_eq!(at_measure["step"], "measure", "{at_measure}");
            let done = r.call(&["done"]);
            let results: Vec<String> = measure_statements(&r, &id)
                .iter()
                .map(|st| st["predicate"]["result"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(results, ["fail", "pass"], "{done}");
        }
    }
    if let Some((before, path)) = template {
        assert_eq!(crate::template::digest(&path), before);
    }
}

#[test]
fn measure_try_runs_the_practice_on_both_sides_and_stores_nothing() {
    if signing_fixture::isolated(
        "signals::measure_try_runs_the_practice_on_both_sides_and_stores_nothing",
    ) {
        return;
    }
    // (name, base product, head product, changed file, exit code, the first line, a part of the text)
    let rows: &[(&str, &str, &str, &str, i32, &str, &str)] = &[
        (
            "pass",
            "bad\n",
            "good\n",
            "docs/product.txt",
            0,
            "pass",
            "base 0/1",
        ),
        (
            "fail",
            "good\n",
            "bad\n",
            "docs/product.txt",
            1,
            "fail",
            "drop 100 points",
        ),
        (
            "nothing to measure",
            "good\n",
            "good\n",
            "notes.txt",
            0,
            "pass",
            "nothing to measure",
        ),
    ];
    for (name, base_product, head_product, changed, code, first, part) in rows {
        let r = Run::new(&format!("measure-try-{}", name.replace(' ', "-")));
        commit_measure_pack(&r, MEASURE_SCRIPT, base_product);
        let base = signing_fixture::git(&r.repo, &["rev-parse", "HEAD"]);
        std::fs::write(r.repo.join("docs/product.txt"), head_product).unwrap();
        std::fs::write(r.repo.join("evals/proof.txt"), "new proof\n").unwrap();
        std::fs::remove_file(r.repo.join("evals/old.txt")).unwrap();
        std::fs::write(r.repo.join(changed), format!("{name}\n")).unwrap();
        r.commit_all();
        let out = support::command()
            .args(["measure", "try", "--base", &base])
            .current_dir(&r.repo)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(
            out.status.code(),
            Some(*code),
            "{name}: {text} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(text.lines().nth(1), Some(*first), "{name}: {text}");
        assert!(text.contains(part), "{name}: {text}");
        assert!(
            text.ends_with("This run is not evidence: nothing was signed or stored.\n"),
            "{name}: {text}"
        );
        // No run, no statement and no evidence ref.
        assert_eq!(
            signing_fixture::git(&r.repo, &["for-each-ref", "refs/adlc"]),
            "",
            "{name}"
        );
        assert!(!r.repo.join(".git/adlc-next/runs").exists(), "{name}");
    }
    // A checkout with work that is not committed: the measured change, the config and the pack are
    // the working tree as it is. Nothing is committed, signed or stored.
    // (name, the limit that the uncommitted pack edit sets, exit code, the first line, a part)
    let rows: &[(&str, Option<&str>, i32, &str, &str)] = &[
        ("dirty change", None, 1, "fail", "limit 5"),
        ("dirty pack", Some("100"), 0, "pass", "base 1/1"),
    ];
    for (name, limit, code, first, part) in rows {
        let r = Run::new(&format!("measure-try-{}", name.replace(' ', "-")));
        commit_measure_pack(&r, MEASURE_SCRIPT, "good\n");
        let base = signing_fixture::git(&r.repo, &["rev-parse", "HEAD"]);
        std::fs::write(r.repo.join("docs/product.txt"), "bad\n").unwrap();
        std::fs::write(r.repo.join("evals/proof.txt"), "new proof\n").unwrap();
        std::fs::remove_file(r.repo.join("evals/old.txt")).unwrap();
        if let Some(limit) = limit {
            let file = r.repo.join("tools/sample-pack/pack.json");
            let text = std::fs::read_to_string(&file).unwrap();
            std::fs::write(
                &file,
                text.replace(
                    "\"maxDropPoints\": 5",
                    &format!("\"maxDropPoints\": {limit}"),
                ),
            )
            .unwrap();
        }
        let status = signing_fixture::git(&r.repo, &["status", "--porcelain"]);
        let out = support::command()
            .args(["measure", "try", "--base", &base])
            .current_dir(&r.repo)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(
            out.status.code(),
            Some(*code),
            "{name}: {text} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(text.lines().nth(1), Some(*first), "{name}: {text}");
        assert!(text.contains(part), "{name}: {text}");
        // The checkout is as the owner left it, and nothing is stored.
        assert_eq!(
            signing_fixture::git(&r.repo, &["status", "--porcelain"]),
            status,
            "{name}"
        );
        assert_eq!(
            signing_fixture::git(&r.repo, &["for-each-ref", "refs/adlc"]),
            "",
            "{name}"
        );
        assert!(!r.repo.join(".git/adlc-next/runs").exists(), "{name}");
    }
    // Without `--base`, the base is the run base of `start`: origin's default branch. `--target`
    // adds a target that the command must report, so a command that does not is inconclusive.
    // (name, extra arguments, exit code, the first line, a part of the text)
    let rows: &[(&str, &[&str], i32, &str, &str)] = &[
        ("default base", &[], 0, "pass", "base origin/main"),
        (
            "extra target",
            &["--target", "area:b"],
            3,
            "inconclusive",
            "area:b",
        ),
    ];
    for (name, extra, code, first, part) in rows {
        let r = Run::new(&format!("measure-try-origin-{}", name.replace(' ', "-")));
        commit_measure_pack(&r, MEASURE_SCRIPT, "bad\n");
        let remote = r.repo.join(".git/missing-remote.git");
        signing_fixture::git(
            &r.repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        signing_fixture::git(&r.repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        std::fs::write(r.repo.join("docs/product.txt"), "good\n").unwrap();
        std::fs::write(r.repo.join("evals/proof.txt"), "new proof\n").unwrap();
        std::fs::remove_file(r.repo.join("evals/old.txt")).unwrap();
        r.commit_all();
        let out = support::command()
            .args(["measure", "try"])
            .args(*extra)
            .current_dir(&r.repo)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(
            out.status.code(),
            Some(*code),
            "{name}: {text} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(text.lines().nth(1), Some(*first), "{name}: {text}");
        assert!(
            text.lines().next().unwrap().starts_with("base "),
            "{name}: {text}"
        );
        assert!(text.contains(part), "{name}: {text}");
    }
}

#[test]
fn a_test_runner_config_change_gets_the_tests_reviewer() {
    if signing_fixture::isolated("signals::a_test_runner_config_change_gets_the_tests_reviewer") {
        return;
    }
    let mut r = Run::new("signals-test-setup");
    r.table = "builtin";
    let p = r.call(&["start", "Edit README.md"]);
    assert_eq!(p["step"], "minimal", "{p}");
    let id = p["run"].as_str().unwrap();
    // The name starts with `vitest.config.`, so the file counts. Docs add no other signal.
    std::fs::write(r.repo.join("vitest.config.md"), "New notes\n").unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["step"], "plan", "{done}");
    let saved = r.saved(id);
    let signals = saved["signals"].as_array().unwrap();
    let ids: Vec<_> = signals.iter().map(|s| s["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["test-setup-change"], "{saved}");
    assert_eq!(signals[0]["from"], "diff", "{saved}");
    let reason = signals[0]["reason"].as_str().unwrap();
    assert!(reason.contains("vitest.config.md"), "{saved}");
    let steps = saved["steps"].as_array().unwrap();
    assert!(steps.contains(&json!("review")), "{saved}");
    assert!(steps.contains(&json!("plan-approval")), "{saved}");
    for step in ["test-first", "mutation"] {
        assert!(!steps.contains(&json!(step)), "{saved}");
    }
    let why = r.call(&["why", "test-setup-change"]);
    assert_eq!(why["reviewers"], json!(["tests"]), "{why}");
}

#[cfg(unix)]
#[test]
fn done_publishes_new_not_run_steps_in_one_push() {
    if signing_fixture::isolated("signals::done_publishes_new_not_run_steps_in_one_push") {
        return;
    }
    if signing_fixture::trace_publication("signals::done_publishes_new_not_run_steps_in_one_push") {
        return;
    }
    let r = Run::new("signals-batched-publication");
    let started = r.call(&["start", "Edit README.md"]);
    assert_eq!(started["step"], "minimal", "{started}");
    let remote = r.repo.join(".git/remote.git");
    signing_fixture::git(
        &r.repo,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=master",
            remote.to_str().unwrap(),
        ],
    );
    signing_fixture::git(
        &r.repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    std::fs::write(r.repo.join("new.rs"), "fn new() {}\n").unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    let id = started["run"].as_str().unwrap();
    assert!(r.chain(id).len() > 1, "exercise multiple missing checks");
    assert_eq!(signing_fixture::publication_push_count(), 1);
    assert_eq!(
        signing_fixture::git(&remote, &["rev-parse", &format!("refs/adlc/cert/{id}")]),
        signing_fixture::git(&r.repo, &["rev-parse", &format!("refs/adlc/cert/{id}")])
    );
}

#[test]
fn minimal_plain_commit_reaches_certificate() {
    if signing_fixture::isolated("signals::minimal_plain_commit_reaches_certificate") {
        return;
    }
    let r = Run::new("signals-minimal-plain-commit");
    let started = r.call(&["start", "Edit README.md"]);
    assert_eq!(started["step"], "minimal", "{started}");
    assert!(
        started["instruction"]
            .as_str()
            .unwrap()
            .contains("git commit -m"),
        "{started}"
    );
    let id = started["run"].as_str().unwrap();
    let unchanged = r.call(&["done"]);
    assert_eq!(unchanged["refusal"]["code"], "not-ready", "{unchanged}");
    assert_eq!(
        unchanged["refusal"]["next"],
        "Make the requested change, commit it, then call done."
    );
    std::fs::write(r.repo.join("README.md"), "Updated docs\n").unwrap();
    let next = r.call(&["next"]);
    assert!(next["instruction"].as_str().unwrap().contains("git commit"));
    let refused = r.call(&["done"]);
    assert_eq!(
        refused["refusal"]["code"], "uncommitted-changes",
        "{refused}"
    );
    let next = r.call(&["next"]);
    let instruction = next["instruction"].as_str().unwrap();
    assert!(instruction.contains("README.md"), "{next}");
    assert!(instruction.contains("git add <paths>"), "{next}");
    assert!(instruction.contains("git commit -m"), "{next}");
    let command = "git add README.md && git commit -m \"Docs\"";
    // The command line holds the run as session `cli`; ask the guard as that holder.
    let request = json!({
        "op":"tool-before", "session":"cli",
        "tool":"bash", "args":{"command":command,"workdir":r.repo}
    });
    let output = support::command()
        .arg("serve")
        .current_dir(&r.repo)
        .env("ADLC_NEXT_STEP_TABLE", r.table)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            writeln!(child.stdin.take().unwrap(), "{request}")?;
            child.wait_with_output()
        })
        .unwrap();
    let allowed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    signing_fixture::git(&r.repo, &["add", "README.md"]);
    signing_fixture::git(&r.repo, &["commit", "-m", "Docs"]);
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    assert!(done["step"].is_null(), "{done}");
    let chain = r.chain(id);
    assert_eq!(chain.len(), 1);
    assert_eq!(chain[0]["predicate"]["step"], "minimal");
}

#[test]
fn minimal_chained_commit_reaches_certificate_without_running_hooks() {
    if signing_fixture::isolated(
        "signals::minimal_chained_commit_reaches_certificate_without_running_hooks",
    ) {
        return;
    }
    for hooks in [false, true] {
        let r = Run::new(if hooks {
            "signals-minimal-hooks-off"
        } else {
            "signals-minimal-chain"
        });
        if hooks {
            signing_fixture::git(&r.repo, &["config", "core.hooksPath", ".husky"]);
            std::fs::create_dir(r.repo.join(".husky")).unwrap();
            let hook = r.repo.join(".husky/pre-commit");
            std::fs::write(&hook, "#!/bin/sh\ntouch hook-ran\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            signing_fixture::git(&r.repo, &["add", ".husky/pre-commit"]);
            signing_fixture::git(
                &r.repo,
                &[
                    "-c",
                    "core.hooksPath=/dev/null",
                    "commit",
                    "-m",
                    "Hook fixture",
                ],
            );
        }
        let started = r.call(&["start", "Edit README.md"]);
        assert_eq!(started["step"], "minimal", "{started}");
        assert!(
            started["instruction"]
                .as_str()
                .unwrap()
                .contains("-c core.hooksPath=/dev/null"),
            "{started}"
        );
        let id = started["run"].as_str().unwrap();
        std::fs::write(r.repo.join("README.md"), "Updated docs\n").unwrap();
        let next = r.call(&["next"]);
        assert!(
            next["instruction"]
                .as_str()
                .unwrap()
                .contains("-c core.hooksPath=/dev/null"),
            "{next}"
        );
        let command = if hooks {
            "git -c core.hooksPath=/dev/null add README.md && git -c core.hooksPath=/dev/null commit -m \"Docs\""
        } else {
            "git add README.md && git commit -m \"Docs\""
        };
        // The command line holds the run as session `cli`; ask the guard as that holder.
        let request = json!({
            "op":"tool-before", "session":"cli",
            "tool":"bash", "args":{"command":command,"workdir":r.repo}
        });
        let output = support::command()
            .arg("serve")
            .current_dir(&r.repo)
            .env("ADLC_NEXT_STEP_TABLE", r.table)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                use std::io::Write;
                writeln!(child.stdin.take().unwrap(), "{request}")?;
                child.wait_with_output()
            })
            .unwrap();
        let allowed: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(allowed["decision"], "allow", "{allowed}");
        let committed = Command::new("sh")
            .args(["-c", command])
            .current_dir(&r.repo)
            .output()
            .unwrap();
        assert!(committed.status.success(), "{committed:?}");
        assert!(!r.repo.join("hook-ran").exists());
        let done = r.call(&["done"]);
        assert_eq!(done["ok"], true, "{done}");
        assert!(done["step"].is_null(), "{done}");
        let chain = r.chain(id);
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0]["predicate"]["step"], "minimal");
    }
}

#[test]
fn minimal_refuses_uncommitted_changes_without_a_closing_statement() {
    if signing_fixture::isolated(
        "signals::minimal_refuses_uncommitted_changes_without_a_closing_statement",
    ) {
        return;
    }
    let r = Run::new("signals-dirty-minimal");
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    std::fs::write(r.repo.join("README.md"), "Uncommitted docs\n").unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["refusal"]["code"], "uncommitted-changes", "{done}");
    assert!(
        done["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("README.md")
    );
    assert!(r.chain(id).is_empty());
    assert_eq!(r.call(&["next"])["step"], "minimal");
    assert_eq!(r.call(&["status"])["finished"], false);
}
/// Model a process killed mid-mutant: `README.md` holds `current`, and the run's journal records
/// the committed `original` and `mutant`, as the mutator writes them.
fn kill_mid_mutant(r: &Run, id: &str, original: &[u8], mutant: &[u8], current: &[u8]) -> PathBuf {
    let hex = |bytes: &[u8]| adlc_evidence::lower_hex(&Sha256::digest(bytes));
    let state = r.repo.join(format!(".git/adlc-next/runs/{id}/mutation"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), original).unwrap();
    std::fs::write(
        state.join("restore.json"),
        json!({"file":"README.md","originalSha256":hex(original),"mutantSha256":hex(mutant)})
            .to_string(),
    )
    .unwrap();
    std::fs::write(r.repo.join("README.md"), current).unwrap();
    state
}

#[test]
fn done_restores_a_leftover_mutant_before_the_clean_tree_check() {
    if signing_fixture::isolated(
        "signals::done_restores_a_leftover_mutant_before_the_clean_tree_check",
    ) {
        return;
    }
    let r = Run::new("signals-mutant-leftover-restored");
    let started = r.call(&["start", "Edit README.md"]);
    assert_eq!(started["step"], "minimal", "{started}");
    let id = started["run"].as_str().unwrap();
    let original = b"New docs\n";
    std::fs::write(r.repo.join("README.md"), original).unwrap();
    r.commit_all();
    let state = kill_mid_mutant(&r, id, original, b"Mutant docs\n", b"Mutant docs\n");
    std::fs::write(
        state.parent().unwrap().join("done-running.json"),
        json!({"session":"s-1","step":"minimal","pid":1,"startedAt":1}).to_string(),
    )
    .unwrap();
    let packet = r.call(&["next"]);
    assert_eq!(packet["interruptedCheck"]["step"], "minimal", "{packet}");
    assert_eq!(packet["mutantLeftover"]["file"], "README.md", "{packet}");
    assert_eq!(packet["mutantLeftover"]["state"], "mutant", "{packet}");
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    assert!(done["step"].is_null(), "{done}");
    assert_eq!(std::fs::read(r.repo.join("README.md")).unwrap(), original);
    assert!(!state.join("restore.json").exists());
    assert!(!state.join("restore.bin").exists());
    assert!(
        !state
            .parent()
            .unwrap()
            .join("done-interrupted.json")
            .exists()
    );
    assert_eq!(r.chain(id).len(), 1);
}

#[test]
fn done_refuses_a_leftover_mutant_after_a_later_edit_and_keeps_the_file() {
    if signing_fixture::isolated(
        "signals::done_refuses_a_leftover_mutant_after_a_later_edit_and_keeps_the_file",
    ) {
        return;
    }
    let r = Run::new("signals-mutant-leftover-changed");
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    let original = b"New docs\n";
    std::fs::write(r.repo.join("README.md"), original).unwrap();
    r.commit_all();
    let edited = b"Mutant docs\nA later edit by the owner.\n";
    let state = kill_mid_mutant(&r, id, original, b"Mutant docs\n", edited);
    std::fs::write(
        state.parent().unwrap().join("done-running.json"),
        json!({"session":"s-1","step":"minimal","pid":1,"startedAt":1}).to_string(),
    )
    .unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["refusal"]["code"], "mutant-leftover", "{done}");
    assert_eq!(done["refusal"]["audience"], "owner", "{done}");
    let next = done["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("Save your later edits to `README.md`") && next.contains("call done again"),
        "{done}"
    );
    assert_eq!(std::fs::read(r.repo.join("README.md")).unwrap(), edited);
    assert!(state.join("restore.json").exists());
    assert!(state.join("restore.bin").exists());
    assert!(r.chain(id).is_empty());
    let packet = r.call(&["next"]);
    assert_eq!(packet["interruptedCheck"]["step"], "minimal", "{packet}");
    assert_eq!(packet["mutantLeftover"]["state"], "changed", "{packet}");
    let instruction = packet["instruction"].as_str().unwrap();
    assert!(!instruction.contains("Commit or remove"), "{packet}");
    assert_eq!(std::fs::read(r.repo.join("README.md")).unwrap(), edited);
}

#[test]
fn why_trust_root_change_names_reason_and_steps() {
    if signing_fixture::isolated("signals::why_trust_root_change_names_reason_and_steps") {
        return;
    }
    let r = Run::new("signals-why");
    r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let p = r.call(&["why", "trust-root-change"]);
    assert_eq!(p["ok"], true, "{p}");
    assert!(
        p["reason"]
            .as_str()
            .unwrap()
            .contains(".github/workflows/ci.yml")
    );
    for step in ["plan-approval", "second-opinion"] {
        assert!(
            p["steps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["step"] == step)
        );
    }
}
#[test]
fn request_signal_survives_quiet_diff() {
    if signing_fixture::isolated("signals::request_signal_survives_quiet_diff") {
        return;
    }
    let r = Run::new("signals-kept");
    let template = if cfg!(unix) {
        Some(Run::template("base"))
    } else {
        None
    };
    let before = template.as_ref().map(|path| crate::template::digest(path));
    let p = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let id = p["run"].as_str().unwrap().to_owned();
    std::fs::write(r.repo.join("README.md"), "Docs\n").unwrap();
    r.finish(p);
    assert!(
        r.saved(&id)["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "trust-root-change" && s["from"] == "request")
    );
    let c = r.chain(&id);
    let last = &c.last().unwrap()["predicate"];
    assert_eq!(last["step"], "certificate");
    assert!(
        last["signals"]
            .as_array()
            .unwrap()
            .contains(&json!("trust-root-change"))
    );
    assert!(c[..c.len() - 1].iter().any(
        |s| s["predicate"]["step"] == "second-opinion" && s["predicate"]["result"] == "not-run"
    ));
    if let Some(path) = template {
        assert_eq!(crate::template::digest(&path), before.unwrap());
    }
}
#[test]
fn dropped_signal_refuses_until_restored() {
    if signing_fixture::isolated("signals::dropped_signal_refuses_until_restored") {
        return;
    }
    let r = Run::new("signals-dropped");
    let mut p = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let id = p["run"].as_str().unwrap().to_owned();
    for question in p["questions"].as_array().unwrap() {
        assert_eq!(
            r.call(&["answer", question["id"].as_str().unwrap(), "continue"])["ok"],
            true
        );
    }
    p = r.call(&["next"]);
    let path = r
        .repo
        .join(format!(".git/adlc-next/runs/{id}/signals.json"));
    let original = std::fs::read(&path).unwrap();
    let mut saved = r.saved(&id);
    saved["signals"]
        .as_array_mut()
        .unwrap()
        .retain(|s| s["id"] != "trust-root-change");
    std::fs::write(
        r.repo
            .join(format!(".git/adlc-next/runs/{id}/signals.json")),
        saved.to_string(),
    )
    .unwrap();
    let chain_before = r.chain(&id);
    let state_path = path.with_file_name("state.json");
    let state_before = std::fs::read(&state_path).unwrap();
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "signals-state", "{refused}");
    assert_eq!(r.chain(&id), chain_before);
    assert_eq!(
        String::from_utf8(std::fs::read(state_path).unwrap()).unwrap(),
        String::from_utf8(state_before).unwrap()
    );
    // A changed signal record now refuses instead of being adopted. Restore
    // exactly the accepted bytes before checking certificate/provenance retention.
    std::fs::write(path, original).unwrap();
    std::fs::write(r.repo.join("README.md"), "Docs\n").unwrap();
    r.finish(p);
    let chain = r.chain(&id);
    let last = &chain.last().unwrap()["predicate"];
    assert_eq!(last["step"], "certificate");
    assert!(
        last["signals"]
            .as_array()
            .unwrap()
            .contains(&json!("trust-root-change"))
    );
    assert!(
        r.saved(&id)["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "trust-root-change" && s["from"] == "request")
    );
}

#[test]
fn chain_only_signal_stays_in_certificate_without_request_or_diff_support() {
    if signing_fixture::isolated(
        "signals::chain_only_signal_stays_in_certificate_without_request_or_diff_support",
    ) {
        return;
    }
    let r = Run::new("signals-chain-only-certificate");
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap().to_owned();
    assert_eq!(r.saved(&id)["signals"], json!([]));
    adlc_evidence::not_run(&adlc_evidence::NotRun {
        repo: &r.repo,
        ticket: &id,
        step: "second-opinion",
        reason: "Synthetic prior risk requirement",
        signals: &["trust-root-change".into()],
        signer: &adlc_evidence::Signer::Unsigned,
    })
    .unwrap();
    std::fs::write(r.repo.join("README.md"), "Synthetic docs change\n").unwrap();
    r.finish(started);
    let chain = r.chain(&id);
    let last = &chain.last().unwrap()["predicate"];
    assert_eq!(last["step"], "certificate");
    assert!(
        last["signals"]
            .as_array()
            .unwrap()
            .contains(&json!("trust-root-change"))
    );
    assert!(
        r.saved(&id)["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|signal| signal["id"] == "trust-root-change" && signal["from"] == "chain")
    );
}

#[test]
fn rewritten_signal_base_refuses_a_minimal_certificate() {
    if signing_fixture::isolated("signals::rewritten_signal_base_refuses_a_minimal_certificate") {
        return;
    }
    let r = Run::new("signals-rewritten-base");
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap();
    let head = commit_workflow(&r);
    let mut saved = r.saved(id);
    saved["base"] = json!(head);
    std::fs::write(
        r.repo
            .join(format!(".git/adlc-next/runs/{id}/signals.json")),
        saved.to_string(),
    )
    .unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["refusal"]["code"], "signals-state", "{done}");
    assert!(!done["refusal"]["next"].as_str().unwrap().is_empty());
    assert!(r.chain(id).is_empty());
}

#[test]
fn legacy_run_without_signal_base_refuses_done_with_restart_instructions() {
    if signing_fixture::isolated(
        "signals::legacy_run_without_signal_base_refuses_done_with_restart_instructions",
    ) {
        return;
    }
    let r = Run::new("signals-legacy-state");
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap();
    let dir = r.repo.join(format!(".git/adlc-next/runs/{id}"));
    let path = dir.join("state.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved.as_object_mut().unwrap().remove("signal_base");
    std::fs::write(&path, saved.to_string()).unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["refusal"]["code"], "signals-state", "{done}");
    let next = done["refusal"]["next"].as_str().unwrap();
    assert!(next.starts_with(
        "Ask the owner to stop this readable open run with the `confirm` action, kind `stop`"
    ));
    assert!(next.contains(id));
    assert!(next.contains("`confirm` with kind `archive`"));
    assert!(next.ends_with(". Call start <request> for a new run."));
    assert!(r.chain(id).is_empty());
    let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(saved.get("signal_base").is_none_or(Value::is_null));
}

#[test]
fn run_without_signal_digest_cannot_adopt_mutable_signals() {
    if signing_fixture::isolated("signals::run_without_signal_digest_cannot_adopt_mutable_signals")
    {
        return;
    }
    let r = Run::new("signals-missing-digest");
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, id);
    let mut state = adlc_core::state::load(&repo.common_dir, id).unwrap();
    state.signals_sha256 = None;
    adlc_core::state::save_atomic(&dir, &state).unwrap();
    std::fs::write(r.repo.join("README.md"), "Synthetic change\n").unwrap();
    r.commit_all();
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "signals-state", "{refused}");
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(
        next.starts_with(
            "Ask the owner to stop this readable open run with the `confirm` action, kind `stop`"
        ),
        "{refused}"
    );
    assert!(next.contains(id), "{refused}");
    assert!(next.contains("`confirm` with kind `archive`"), "{refused}");
    assert!(
        next.ends_with(". Call start <request> for a new run."),
        "{refused}"
    );
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("digest"),
        "{refused}"
    );
    assert!(r.chain(id).is_empty());
    assert!(
        adlc_core::state::load(&repo.common_dir, id)
            .unwrap()
            .signals_sha256
            .is_none()
    );
}

#[test]
fn missing_signal_state_refuses_done() {
    if signing_fixture::isolated("signals::missing_signal_state_refuses_done") {
        return;
    }
    let r = Run::new("signals-missing-done");
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap();
    commit_workflow(&r);
    std::fs::remove_file(
        r.repo
            .join(format!(".git/adlc-next/runs/{id}/signals.json")),
    )
    .unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["refusal"]["code"], "signals-state", "{done}");
    assert!(!done["refusal"]["next"].as_str().unwrap().is_empty());
    assert!(r.chain(id).is_empty());
}

#[test]
fn missing_signal_state_refuses_each_signal_reader() {
    if signing_fixture::isolated("signals::missing_signal_state_refuses_each_signal_reader") {
        return;
    }
    let r = Run::new("signals-missing-readers");
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap();
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, id);
    let mut state = adlc_core::state::load(&repo.common_dir, id).unwrap();
    std::fs::remove_file(dir.join("signals.json")).unwrap();
    let table = adlc_core::steps::signals_fixture();
    let results = [
        adlc_core::signals::ids(&dir, &table).map(|_| ()),
        adlc_core::signals::signal_ids(&dir, &table).map(|_| ()),
        adlc_core::signals::after(&repo, &mut state, &table, "minimal", true),
    ];
    for result in results {
        let refusal = result.expect_err("missing signal state must not fall back");
        assert_eq!(refusal.code, "signals-state");
        assert!(!refusal.next.is_empty());
    }
}

#[test]
fn diff_recompute_recovers_signal_without_an_earlier_statement() {
    if signing_fixture::isolated(
        "signals::diff_recompute_recovers_signal_without_an_earlier_statement",
    ) {
        return;
    }
    let r = Run::new("signals-recompute-only");
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap().to_owned();
    commit_workflow(&r);
    assert!(r.chain(&id).is_empty());
    assert_eq!(r.saved(&id)["signals"], json!([]));
    r.finish(p);
    let chain = r.chain(&id);
    let last = &chain.last().unwrap()["predicate"];
    assert_eq!(last["step"], "certificate");
    assert!(
        last["signals"]
            .as_array()
            .unwrap()
            .contains(&json!("trust-root-change"))
    );
}

fn commit_workflow(r: &Run) -> String {
    std::fs::create_dir_all(r.repo.join(".github/workflows")).unwrap();
    std::fs::write(r.repo.join(".github/workflows/ci.yml"), "run: true\n").unwrap();
    for args in [
        vec!["add", ".github/workflows/ci.yml"],
        vec!["commit", "--quiet", "-m", "Workflow fixture"],
    ] {
        let out = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(&r.repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let out = adlc_conformance::test_env::git()
        .args(["rev-parse", "HEAD"])
        .current_dir(&r.repo)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn premortem_not_run_is_recorded_without_asking_a_person() {
    if signing_fixture::isolated("signals::premortem_not_run_is_recorded_without_asking_a_person") {
        return;
    }
    let r = Run::new("signals-premortem");
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"signals":{"sensitive-code":{"paths":["auth/**"]}}}"#,
    )
    .unwrap();
    r.commit_all();
    let p = r.call(&["start", "Edit auth/README.md"]);
    let id = p["run"].as_str().unwrap();
    // Premortem only advises: a missing one never asks a person or stops the run.
    assert!(
        !p["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|q| q["id"] == "not-run-premortem"),
        "{p}"
    );
    assert!(r.chain(id).iter().any(|s| {
        s["predicate"]["step"] == "premortem"
            && s["predicate"]["result"] == "not-run"
            && s["predicate"]["reason"]
                .as_str()
                .unwrap()
                .contains("not built")
    }));
}
#[test]
fn judge_unavailable_adds_signals() {
    if signing_fixture::isolated("signals::judge_unavailable_adds_signals") {
        return;
    }
    let mut r = Run::new("signals-no-key");
    r.key.clear();
    let p = r.call(&["start", "Improve it"]);
    let s = r.saved(p["run"].as_str().unwrap());
    for id in ["behavior-change", "unclear-request"] {
        let signal = s["signals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .unwrap();
        assert!(signal["reason"].as_str().unwrap().contains("unavailable"));
    }
    assert!(r.stub.requests().is_empty());
}

#[test]
fn start_asks_only_the_harness_judge_even_with_a_provider_route() {
    if signing_fixture::isolated(
        "signals::start_asks_only_the_harness_judge_even_with_a_provider_route",
    ) {
        return;
    }
    // Each row sets up a route that a provider judge would use. None of them gets a call.
    for route in ["gateway-key", "pinned", "endpoint"] {
        let mut run = Run::new("signals-judge-route");
        run.stub = Stub::with_catalogue(
            vec![],
            Response::json(200, json!({"data":[{"id":"acme/listed"}]})),
        );
        let mut config = json!({"models":{"strengths":{"cheap":"acme/small"}}});
        if route == "pinned" {
            config["models"]["roles"] = json!({"judge":"acme/pinned"});
        }
        if route == "endpoint" {
            run.env.push(("ADLC_JUDGE_URL", run.stub.url().to_string()));
            run.env.push((
                "ADLC_JUDGE_API_KEY",
                ["synthetic", "judge", "key"].join("-"),
            ));
        }
        std::fs::create_dir_all(run.repo.join(".adlc")).unwrap();
        std::fs::write(run.repo.join(".adlc/config.json"), config.to_string()).unwrap();
        run.commit_all();
        let started = run.call(&["start", "Edit README.md"]);
        assert_eq!(started["ok"], true, "{route}: {started}");
        assert_eq!(started["step"], "minimal", "{route}: {started}");
        let id = started["run"].as_str().unwrap();
        assert_eq!(run.saved(id)["startJudge"], "harness", "{route}");
        assert_eq!(run.judge.borrow().signal_packets(), 1, "{route}");
        let dir = run.repo.join(format!(".git/adlc-next/runs/{id}"));
        let log: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let judges: Vec<_> = log
            .iter()
            .filter(|event| event["event"] == "judge")
            .collect();
        assert_eq!(judges.len(), 1, "{route}: {log:?}");
        assert_eq!(judges[0]["source"], "harness", "{route}");
        assert!(judges[0]["model"].is_null(), "{route}");
        assert!(!dir.join("spend.jsonl").exists(), "{route}");
        assert!(run.stub.requests().is_empty(), "{route}");
        assert!(run.stub.catalogue_requests().is_empty(), "{route}");
    }
}

#[test]
fn spec_paths_add_sensitive_code_when_plan_finishes() {
    if signing_fixture::isolated("signals::spec_paths_add_sensitive_code_when_plan_finishes") {
        return;
    }
    spec_paths_add_sensitive_code(false);
}

#[test]
fn spec_paths_add_sensitive_code_when_questions_finish() {
    if signing_fixture::isolated("signals::spec_paths_add_sensitive_code_when_questions_finish") {
        return;
    }
    spec_paths_add_sensitive_code(true);
}

fn spec_paths_add_sensitive_code(after_questions: bool) {
    let mut r = Run::with_judge(
        "signals-plan-path",
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"none","reason":"docs"},
            {"signal":"unclear-request","verdict":"add","reason":"needs planning"}
        ]}),
    );
    r.table = "builtin";
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"signals":{"sensitive-code":{"paths":["auth/**"]}},"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    r.commit_all();
    let started = r.call(&["start", "Clarify the documentation"]);
    assert_eq!(started["step"], "plan", "{started}");
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    let has_sensitive = |saved: &Value| {
        saved["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "sensitive-code")
    };
    assert!(!has_sensitive(&r.saved(id)));
    support::planning::write_plan(&r.repo, id);
    if after_questions {
        let packet = r.call(&["done"]);
        assert_eq!(packet["step"], "questions", "{packet}");
        assert!(!has_sensitive(&r.saved(id)));
    }
    let spec = support::planning::SPEC.replace(
        "Keep exported rows readable.",
        "Keep exported rows readable in `auth/README.md`.",
    );
    std::fs::write(
        r.repo.join(format!(".adlc/changes/{id_folder}/spec.md")),
        spec,
    )
    .unwrap();
    r.commit_all();
    let packet = r.call(&["done"]);
    let saved = r.saved(id);
    assert!(has_sensitive(&saved), "{saved}");
    assert!(
        saved["signals"].as_array().unwrap().iter().any(|s| {
            s["id"] == "sensitive-code"
                && s["from"] == "request"
                && s["reason"].as_str().unwrap().contains("auth/README.md")
        }),
        "{saved}"
    );
    let steps = saved["steps"].as_array().unwrap();
    let position = |step| steps.iter().position(|s| s == step).unwrap();
    assert!(
        position("plan-approval") < position("second-opinion"),
        "{saved}"
    );
    // Premortem runs after approval and asks no person before it.
    assert!(position("plan-approval") < position("premortem"), "{saved}");
    assert!(
        !packet["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|q| q["id"] == "not-run-premortem"),
        "{packet}"
    );
    let next_step = if after_questions {
        "plan-approval"
    } else {
        "questions"
    };
    assert_eq!(packet["step"], next_step, "{packet}");
    assert_eq!(
        r.judge.borrow().signal_packets(),
        1,
        "only start asks the judge"
    );
}

#[test]
fn spec_paths_ignore_appendix_and_run_folder() {
    if signing_fixture::isolated("signals::spec_paths_ignore_appendix_and_run_folder") {
        return;
    }
    let r = Run::with_judge(
        "signals-spec-ignore",
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"none","reason":"docs"},
            {"signal":"unclear-request","verdict":"add","reason":"needs planning"}
        ]}),
    );
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"signals":{"sensitive-code":{"paths":["auth/**",".adlc/changes/**"]}}}"#,
    )
    .unwrap();
    r.commit_all();
    let started = r.call(&["start", "Clarify the documentation"]);
    assert_eq!(started["step"], "plan", "{started}");
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    support::planning::write_plan(&r.repo, id);
    let spec = support::planning::SPEC
        .replace(
            "Keep exported rows readable.",
            &format!(
                "Keep exported rows readable in `.adlc/changes/{id_folder}/` (see `.adlc/changes/{id_folder}/notes.txt`)."
            ),
        )
        .replace("\n---\n", "\n--- \n")
        .replace(
            "Add a text writer.",
            "Edit `AGENTS.md`, `.adlc/config.json` and `auth/README.md`. No check: read only.",
        );
    std::fs::write(
        r.repo.join(format!(".adlc/changes/{id_folder}/spec.md")),
        spec,
    )
    .unwrap();
    let packet = r.call(&["done"]);
    let saved = r.saved(id);
    assert!(
        !saved["signals"].as_array().unwrap().iter().any(|s| {
            matches!(
                s["id"].as_str(),
                Some("trust-root-change" | "sensitive-code")
            )
        }),
        "{saved}"
    );
    assert_eq!(packet["step"], "questions", "{packet}");
}

#[test]
fn spec_paths_use_the_parser_boundary_after_the_first_section() {
    if signing_fixture::isolated(
        "signals::spec_paths_use_the_parser_boundary_after_the_first_section",
    ) {
        return;
    }
    let r = spec_boundary_run();
    let started = r.call(&["start", "Clarify the documentation"]);
    assert_eq!(started["step"], "plan", "{started}");
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    support::planning::write_plan(&r.repo, id);
    let spec = support::planning::SPEC
        .replace("# Export rows\n", "# Export rows\n\n---\n")
        .replace("Keep exported rows readable.", "Edit `.adlc/config.json`.");
    assert!(adlc_ticket::spec::parse(&spec).is_ok());
    std::fs::write(
        r.repo.join(format!(".adlc/changes/{id_folder}/spec.md")),
        spec,
    )
    .unwrap();
    let packet = r.call(&["done"]);
    assert_spec_trust_signal(&r.saved(id), ".adlc/config.json", &packet);
}

#[test]
fn spec_paths_scan_all_text_when_the_spec_has_no_valid_boundary() {
    if signing_fixture::isolated(
        "signals::spec_paths_scan_all_text_when_the_spec_has_no_valid_boundary",
    ) {
        return;
    }
    for divider in ["\n---\n", "\n"] {
        let r = spec_boundary_run();
        let started = r.call(&["start", "Clarify the documentation"]);
        assert_eq!(started["step"], "plan", "{started}");
        let id = started["run"].as_str().unwrap();
        let id_folder = adlc_evidence::run_folder::name(id, None);
        support::planning::write_plan(&r.repo, id);
        let spec = support::planning::SPEC
            .replace("\n---\n", divider)
            .replace("## Appendix", "## Unknown heading")
            .replace("Add a text writer.", "Edit `AGENTS.md`.");
        assert!(adlc_ticket::spec::parse(&spec).is_err());
        std::fs::write(
            r.repo.join(format!(".adlc/changes/{id_folder}/spec.md")),
            spec,
        )
        .unwrap();
        // `done` rejects an invalid spec before signal routing. Exercise the fallback directly.
        let repo = adlc_core::git::discover(&r.repo).unwrap();
        let mut state = adlc_core::state::load(&repo.common_dir, id).unwrap();
        adlc_core::signals::after(
            &repo,
            &mut state,
            &adlc_core::steps::signals_fixture(),
            "plan",
            false,
        )
        .unwrap();
        assert_spec_trust_signal(&r.saved(id), "AGENTS.md", &Value::Null);
    }
}

fn spec_boundary_run() -> Run {
    Run::with_judge(
        "signals-spec-boundary",
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"none","reason":"docs"},
            {"signal":"unclear-request","verdict":"add","reason":"needs planning"}
        ]}),
    )
}

fn assert_spec_trust_signal(saved: &Value, path: &str, packet: &Value) {
    assert!(
        saved["signals"].as_array().unwrap().iter().any(|s| {
            s["id"] == "trust-root-change"
                && s["from"] == "request"
                && s["reason"].as_str().unwrap().contains(path)
        }),
        "{saved}; packet: {packet}"
    );
}

#[test]
fn spec_paths_raise_sensitive_code_when_current_config_is_broken() {
    if signing_fixture::isolated(
        "signals::spec_paths_raise_sensitive_code_when_current_config_is_broken",
    ) {
        return;
    }
    let r = Run::with_judge(
        "signals-spec-broken-config",
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"none","reason":"docs"},
            {"signal":"unclear-request","verdict":"add","reason":"needs planning"}
        ]}),
    );
    let started = r.call(&["start", "Clarify the documentation"]);
    assert_eq!(started["step"], "plan", "{started}");
    let id = started["run"].as_str().unwrap();
    support::planning::write_plan(&r.repo, id);
    std::fs::write(r.repo.join(".adlc/config.json"), "{").unwrap();
    let reply = r.call(&["done"]);
    let saved = r.saved(id);
    assert!(
        saved["signals"].as_array().unwrap().iter().any(|s| {
            s["id"] == "sensitive-code"
                && s["from"] == "repo-config"
                && s["reason"]
                    .as_str()
                    .unwrap()
                    .contains("Cannot read current signal config")
        }),
        "{saved}; packet: {reply}"
    );
}

#[test]
fn diff_uses_removed_base_patterns_and_adds_steps() {
    if signing_fixture::isolated("signals::diff_uses_removed_base_patterns_and_adds_steps") {
        return;
    }
    let r = Run::new("signals-base-config");
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::create_dir_all(r.repo.join("auth")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"signals":{"sensitive-code":{"paths":["auth/**"]}}}"#,
    )
    .unwrap();
    std::fs::write(r.repo.join("auth/README.md"), "Old docs\n").unwrap();
    for args in [
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Base settings",
        ],
    ] {
        assert!(
            adlc_conformance::test_env::git()
                .args(args)
                .current_dir(&r.repo)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap();
    assert_eq!(p["step"], "minimal");
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"signals":{"sensitive-code":{"paths":[]}}}"#,
    )
    .unwrap();
    std::fs::write(r.repo.join("auth/README.md"), "New docs\n").unwrap();
    r.commit_all();
    let p = r.call(&["done"]);
    assert_eq!(p["step"], "plan", "{p}");
    assert_eq!(p["waitingFor"], "owner");
    let s = r.saved(id);
    assert!(
        s["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "sensitive-code" && s["from"] == "repo-config")
    );
    assert!(
        s["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("plan-approval"))
    );
    assert!(
        r.chain(id)
            .iter()
            .all(|s| s["predicate"]["result"] == "not-run")
    );
}

#[test]
fn minimal_refuses_empty_diff() {
    if signing_fixture::isolated("signals::minimal_refuses_empty_diff") {
        return;
    }
    let r = Run::new("signals-empty");
    r.call(&["start", "Edit README.md"]);
    let p = r.call(&["done"]);
    assert_eq!(p["refusal"]["code"], "not-ready");
    assert!(p["refusal"]["next"].as_str().unwrap().contains("Make"));
}

#[test]
fn not_run_stop_does_not_close_the_run() {
    if signing_fixture::isolated("signals::not_run_stop_does_not_close_the_run") {
        return;
    }
    let r = Run::new("signals-stop");
    let p = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let id = p["run"].as_str().unwrap();
    let q = p["questions"][0]["id"].as_str().unwrap();
    assert!(q.starts_with("not-run-"));
    let p = r.call(&["answer", q, "stop"]);
    assert!(p["step"].is_null());
    assert_eq!(r.call(&["status"])["status"], "stopped");
    assert!(
        r.chain(id)
            .iter()
            .all(|s| s["predicate"]["result"] == "not-run")
    );
}
#[test]
fn minimal_checks_scripts_under_the_run_directory() {
    if signing_fixture::isolated("signals::minimal_checks_scripts_under_the_run_directory") {
        return;
    }
    let r = Run::new("signals-run-script");
    let p = r.call(&["start", "Edit README.md"]);
    assert_eq!(p["step"], "minimal");
    let dir = r.repo.join(".adlc/changes/x");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("hook.sh"), "execute\n").unwrap();
    r.commit_all();
    let p = r.call(&["done"]);
    assert_eq!(p["ok"], true, "{p}");
    assert_eq!(p["step"], "plan");
    let s = r.saved(p["run"].as_str().unwrap());
    assert!(
        s["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "trust-root-change")
    );
}
#[test]
fn planner_ids_survive_foreign_sources_extra_fields_and_ticket_rewrite() {
    if signing_fixture::isolated(
        "signals::planner_ids_survive_foreign_sources_extra_fields_and_ticket_rewrite",
    ) {
        return;
    }
    let r = Run::new("signals-planner-ids");
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    support::planning::write_plan(&r.repo, id);
    let path = r
        .repo
        .join(format!(".adlc/changes/{id_folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["signals"] = json!([
        {"id":"sensitive-code","from":"ci","reason":format!("\n{}", "risk".repeat(100)),"extra":true},
        {"id":"unclear-request","from":"ci","reason":"owner decision","extra":true},
        {"id":"trust-root-change","from":"future-source","reason":"policy","extra":true}
    ]);
    std::fs::write(&path, ticket.to_string()).unwrap();
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let mut state = adlc_core::state::load(&repo.common_dir, id).unwrap();
    adlc_core::signals::after(
        &repo,
        &mut state,
        &adlc_core::steps::signals_fixture(),
        "plan",
        false,
    )
    .unwrap();
    let ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for id in ["sensitive-code", "unclear-request", "trust-root-change"] {
        let signal = ticket["signals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .unwrap();
        assert_eq!(signal["from"], "request");
        let reason = signal["reason"].as_str().unwrap();
        assert!(reason.starts_with("planner: "));
        assert!(reason.chars().count() <= 200);
        assert!(!reason.chars().any(char::is_control));
        assert!(signal.get("extra").is_none());
    }
}

#[test]
fn agent_edit_refusal_names_the_sealed_copy() {
    if signing_fixture::isolated("signals::agent_edit_refusal_names_the_sealed_copy") {
        return;
    }
    let r = Run::new("signals-sealed-copy");
    let started = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    for question in started["questions"].as_array().unwrap() {
        r.call(&["answer", question["id"].as_str().unwrap(), "continue"]);
    }
    support::planning::write_plan(&r.repo, id);
    let approval = r.call(&["done"]);
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    let path = format!(".adlc/changes/{id_folder}/ticket.json");
    let state = r.repo.join(format!(".git/adlc-next/runs/{id}"));
    let seal = std::fs::read(state.join("ticket-seal.json")).unwrap();
    let original = std::fs::read(r.repo.join(&path)).unwrap();
    let mut edited: Value = serde_json::from_slice(&original).unwrap();
    edited["title"] = json!("Unsealed edit");
    let edit = edited.to_string();
    std::fs::write(r.repo.join(&path), &edit).unwrap();
    r.commit_all();
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    let next = refused["refusal"]["next"].as_str().unwrap();
    let quoted = |path: &std::path::Path| {
        format!(
            "'{}'",
            user_path(&path.canonicalize().unwrap()).replace('\'', "'\\''")
        )
    };
    assert_eq!(
        next,
        format!(
            "Restore {path} from the core's sealed copy, in a POSIX shell: cp {} {}, then call done again.",
            quoted(&state.join("ticket-sealed.json")),
            quoted(&r.repo.join(&path)),
        ),
        "{refused}"
    );
    assert_eq!(std::fs::read(r.repo.join(&path)).unwrap(), edit.as_bytes());
    assert_eq!(std::fs::read(state.join("ticket-seal.json")).unwrap(), seal);
    assert_eq!(
        std::fs::read(state.join("ticket-sealed.json")).unwrap(),
        original
    );
    std::fs::copy(state.join("ticket-sealed.json"), r.repo.join(path)).unwrap();
    adlc_packs::test_record::verify_ticket(
        &r.repo,
        &adlc_evidence::run_folder::name(id, None),
        &state,
    )
    .unwrap();
}
fn user_path(p: &std::path::Path) -> String {
    #[cfg(windows)]
    {
        let path = p.to_string_lossy().replace('\\', "/");
        if let Some(path) = path.strip_prefix("//?/UNC/") {
            format!("//{path}")
        } else {
            path.strip_prefix("//?/").unwrap_or(&path).to_owned()
        }
    }
    #[cfg(not(windows))]
    p.to_string_lossy().into_owned()
}

#[test]
fn committed_branch_changes_before_start_are_classified_from_merge_base() {
    if signing_fixture::isolated(
        "signals::committed_branch_changes_before_start_are_classified_from_merge_base",
    ) {
        return;
    }
    let r = Run::new("signals-branch-base");
    let git = |args: &[&str]| {
        let out = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(&r.repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let base = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &base]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    std::fs::create_dir_all(r.repo.join(".github/workflows")).unwrap();
    std::fs::write(r.repo.join(".github/workflows/ci.yml"), "run: true\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.test",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-m",
        "Workflow fixture",
    ]);
    // Text on the default branch remains a normal run, even with commits ahead.
    git(&["branch", "-M", "main"]);
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap();
    assert_eq!(p["step"], "minimal");
    assert_eq!(r.saved(id)["base"], base);
    // This run must make its own change before checking the whole branch.
    std::fs::write(r.repo.join("README.md"), "Run's own change\n").unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["step"], "plan", "{done}");
    assert!(
        r.saved(id)["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "trust-root-change" && s["from"] == "diff")
    );
}
#[test]
fn why_uses_saved_step_states_for_present_and_absent_signals() {
    if signing_fixture::isolated(
        "signals::why_uses_saved_step_states_for_present_and_absent_signals",
    ) {
        return;
    }
    let r = Run::new("signals-why-saved");
    let p = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let id = p["run"].as_str().unwrap();
    let mut saved = r.saved(id);
    let not_run = saved["notRun"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|n| n["step"] == "second-opinion")
        .unwrap();
    not_run["reason"] = json!("saved review limitation");
    std::fs::write(
        r.repo
            .join(format!(".git/adlc-next/runs/{id}/signals.json")),
        saved.to_string(),
    )
    .unwrap();
    let present = r.call(&["why", "trust-root-change"]);
    let step = present["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == "second-opinion")
        .unwrap();
    assert_eq!(step["state"], "not-run");
    assert_eq!(step["reason"], "saved review limitation");
    let absent = r.call(&["why", "behavior-change"]);
    assert_eq!(absent["present"], false);
    // An absent signal says `would-add` only for a step the run lacks and this
    // version has. The run's steps and missing steps keep their own states.
    let states: Vec<_> = absent["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["step"].as_str().unwrap(), s["state"].as_str().unwrap()))
        .collect();
    assert_eq!(
        states,
        [
            ("plan", "in-run"),
            ("premortem", "not-run"),
            ("test-first", "not-run"),
            ("build", "not-run"),
            ("mutation", "not-run"),
            ("review", "not-run"),
        ]
    );
    assert!(
        absent["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["state"] == "not-run")
            .all(|s| s["reason"].as_str().is_some_and(|r| !r.trim().is_empty()))
    );
}
#[test]
fn not_run_questions_come_with_the_approval_request_unless_a_policy_settles_them() {
    let name =
        "signals::not_run_questions_come_with_the_approval_request_unless_a_policy_settles_them";
    if signing_fixture::isolated(name) {
        return;
    }
    // Row: name, the base's humanGates section, whether not-run comes with the request.
    for (label, gates, with_request) in [
        ("no-policy", None, true),
        ("policy", Some(json!({"level":"strict"})), false),
    ] {
        let r = Run::new(&format!("signals-not-run-{label}"));
        if let Some(gates) = gates {
            std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
            std::fs::write(
                r.repo.join(".adlc/config.json"),
                json!({"humanGates": gates}).to_string(),
            )
            .unwrap();
            r.commit_all();
        }
        let started = r.call(&["start", "Edit .github/workflows/ci.yml"]);
        let id = started["run"].as_str().unwrap();
        for question in started["questions"].as_array().into_iter().flatten() {
            let question = question["id"].as_str().unwrap();
            assert_eq!(r.call(&["answer", question, "continue"])["ok"], true);
        }
        support::planning::write_plan(&r.repo, id);
        let id_folder = adlc_evidence::run_folder::name(id, None);
        let path = r
            .repo
            .join(format!(".adlc/changes/{id_folder}/ticket.json"));
        let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        ticket["signals"] = json!([]);
        std::fs::write(&path, ticket.to_string()).unwrap();
        let ids = |reply: &Value, prefix: &str| -> Vec<String> {
            reply["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|q| q["id"].as_str())
                .filter(|id| id.starts_with(prefix))
                .map(str::to_owned)
                .collect()
        };
        let request = r.call(&["done"]);
        assert_eq!(request["step"], "plan-approval", "{label}: {request}");
        assert_eq!(
            !ids(&request, "not-run-").is_empty(),
            with_request,
            "{label}: {request}"
        );
        for question in ids(&request, "not-run-") {
            assert_eq!(r.call(&["answer", &question, "continue"])["ok"], true);
        }
        r.call(&["answer", &ids(&request, "approval-")[0], "approve"]);
        let approved = r.call(&["done"]);
        assert_eq!(approved["ok"], true, "{label}: {approved}");
        assert_eq!(
            ids(&approved, "not-run-").is_empty(),
            with_request,
            "{label}: {approved}"
        );
    }
}
#[test]
fn approval_revision_keeps_new_planner_signals_and_questions() {
    if signing_fixture::isolated(
        "signals::approval_revision_keeps_new_planner_signals_and_questions",
    ) {
        return;
    }
    let r = Run::new("signals-approval-revision");
    let started = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    for question in started["questions"].as_array().unwrap() {
        assert_eq!(
            r.call(&["answer", question["id"].as_str().unwrap(), "continue"])["ok"],
            true
        );
    }
    support::planning::write_plan(&r.repo, id);
    let dir = r.repo.join(format!(".adlc/changes/{id_folder}"));
    let path = dir.join("ticket.json");
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["signals"] = json!([]);
    std::fs::write(&path, ticket.to_string()).unwrap();
    let approval = r.call(&["done"]);
    assert_eq!(approval["step"], "plan-approval");
    // The steps that this run cannot do are asked in the same turn as the approval request.
    let open = |reply: &Value, prefix: &str| -> Vec<String> {
        reply["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|q| q["id"].as_str())
            .filter(|id| id.starts_with(prefix))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(open(&approval, "approval-").len(), 1, "{approval}");
    assert!(!open(&approval, "not-run-").is_empty(), "{approval}");
    let change = r.call(&["answer", &open(&approval, "approval-")[0], "change"]);
    r.call(&[
        "answer",
        &open(&change, "change-")[0],
        "Add a security review.",
    ]);
    ticket = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["signals"] =
        json!([{"id":"sensitive-code","from":"request","reason":"revision adds security work"}]);
    std::fs::write(&path, ticket.to_string()).unwrap();
    let spec = std::fs::read_to_string(dir.join("spec.md")).unwrap();
    std::fs::write(
        dir.join("spec.md"),
        spec.replace("Rows are exported.", "Rows are saved."),
    )
    .unwrap();
    std::fs::write(
        dir.join("questions.json"),
        json!([{"id":"D1","text":"Which security boundary?","options":[],"recommended":"Isolate requests.","reason":"Keeps requests separate."}]).to_string(),
    )
    .unwrap();
    let revised = r.call(&["done"]);
    assert_eq!(revised["ok"], true, "{revised}");
    // The new planner question is asked before a new approval request.
    assert_eq!(revised["questions"][0]["id"], "D1", "{revised}");
    assert_eq!(r.call(&["answer", "D1", "Isolate requests."])["ok"], true);
    ticket = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for decision in ticket["decisions"].as_array_mut().unwrap() {
        if decision["id"] == "D1" {
            decision["noChange"] = json!(true);
        }
    }
    std::fs::write(&path, ticket.to_string()).unwrap();
    let request = r.call(&["done"]);
    assert_eq!(request["ok"], true, "{request}");
    // The steps that the run still cannot do come with the new request too.
    assert!(!open(&request, "not-run-").is_empty(), "{request}");
    for id in open(&request, "not-run-") {
        assert_eq!(r.call(&["answer", &id, "continue"])["ok"], true);
    }
    r.call(&["answer", &open(&request, "approval-")[0], "approve"]);
    let passed = r.call(&["done"]);
    assert_eq!(passed["ok"], true, "{passed}");
    // The approval of the same plan carries over, so no new request opens (contract §5,
    // "Signals after approval"). The full run held review from the start, so its not-run
    // question came with the approval request, and nothing more is asked now.
    assert_eq!(passed["step"], "questions", "{passed}");
    assert!(open(&passed, "not-run-").is_empty(), "{passed}");
    assert!(open(&passed, "approval-").is_empty(), "{passed}");
    let saved = r.saved(id);
    let ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for value in [&saved, &ticket] {
        for signal in ["sensitive-code", "owner-decision"] {
            assert!(
                value["signals"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|s| s["id"] == signal),
                "{value}"
            );
        }
    }
    assert!(
        saved["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("questions"))
    );
}
fn branch_before_start(r: &Run, reference: &str) -> (String, String) {
    let git = |args: &[&str]| {
        let out = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(&r.repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let base = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", reference, &base]);
    std::fs::create_dir_all(r.repo.join(".github/workflows")).unwrap();
    std::fs::write(r.repo.join(".github/workflows/ci.yml"), "run: true\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.test",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-m",
        "Pre-start workflow",
    ]);
    (base, git(&["rev-parse", "HEAD"]))
}

#[test]
fn run_base_ignores_replace_graft() {
    if signing_fixture::isolated("signals::run_base_ignores_replace_graft") {
        return;
    }
    let r = Run::new("signals-replace-graft");
    let (base, head) = branch_before_start(&r, "refs/remotes/origin/main");
    let side = signing_fixture::git(
        &r.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            &format!("{base}^{{tree}}"),
            "-p",
            &base,
            "-m",
            "Remote side",
        ],
    );
    signing_fixture::git(&r.repo, &["update-ref", "refs/remotes/origin/main", &side]);
    // Make the remote tip appear to descend from the branch tip, without a cycle.
    signing_fixture::git(&r.repo, &["replace", "--graft", &side, &head]);
    assert_eq!(
        signing_fixture::git(&r.repo, &["merge-base", "origin/main", "HEAD"]),
        head
    );
    assert_eq!(
        signing_fixture::git(
            &r.repo,
            &["--no-replace-objects", "merge-base", "origin/main", "HEAD"]
        ),
        base
    );
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    std::fs::write(r.repo.join("README.md"), "Own docs change\n").unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    assert!(
        r.saved(id)["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "trust-root-change")
    );
    assert_eq!(r.saved(id)["base"], base);
}

#[test]
fn chain_signal_schedules_its_steps() {
    if signing_fixture::isolated("signals::chain_signal_schedules_its_steps") {
        return;
    }
    let r = Run::new("signals-chain-steps");
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    adlc_evidence::not_run(&adlc_evidence::NotRun {
        repo: &r.repo,
        ticket: id,
        step: "review",
        reason: "Synthetic prior signal.",
        signals: &["behavior-change".into(), "future-signal".into()],
        signer: &adlc_evidence::Signer::Unsigned,
    })
    .unwrap();
    std::fs::write(r.repo.join("README.md"), "Own docs change\n").unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    let saved = r.saved(id);
    for id in ["behavior-change", "future-signal"] {
        assert!(
            saved["signals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["id"] == id && s["from"] == "chain"),
            "{saved}"
        );
    }
    let mut set = adlc_signals::SignalSet::default();
    set.merge([adlc_signals::Signal {
        id: adlc_signals::SignalId::BehaviorChange,
        from: adlc_signals::Source::Request,
        reason: "expected".into(),
    }]);
    let table = adlc_core::steps::signals_fixture();
    let expected = adlc_signals::steps::derive(&set, &table.ids());
    let expected = adlc_signals::steps::reschedule(&["minimal".into()], 0, &expected.steps);
    assert_eq!(saved["steps"], json!(expected));
    assert!(
        adlc_core::signals::signal_ids(&r.repo.join(format!(".git/adlc-next/runs/{id}")), &table)
            .unwrap()
            .contains(&"future-signal".into())
    );
}

#[test]
fn broken_chain_refuses_before_deriving_steps() {
    if signing_fixture::isolated("signals::broken_chain_refuses_before_deriving_steps") {
        return;
    }
    let r = Run::new("signals-broken-chain");
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    signing_fixture::git(
        &r.repo,
        &["update-ref", &format!("refs/adlc/cert/{id}"), "HEAD"],
    );
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let mut state = adlc_core::state::load(&repo.common_dir, id).unwrap();
    let expected =
        adlc_evidence::check_chain(&r.repo, id, &adlc_evidence::Verify::Unsigned).unwrap_err();
    let path = r
        .repo
        .join(format!(".git/adlc-next/runs/{id}/signals.json"));
    let before = std::fs::read(&path).unwrap();
    assert!(r.saved(id)["signals"].as_array().unwrap().is_empty());
    std::fs::write(r.repo.join("app.rs"), "fn answer() -> u8 { 42 }\n").unwrap();
    let diff = adlc_signals::read_diff(&r.repo, Some("HEAD")).unwrap();
    assert!(
        adlc_signals::diff_rules(&diff, &adlc_signals::RepoRules::default())
            .raised
            .iter()
            .any(|s| s.id == adlc_signals::SignalId::BehaviorChange)
    );
    let error = adlc_core::signals::after(
        &repo,
        &mut state,
        &adlc_core::steps::signals_fixture(),
        "minimal",
        false,
    )
    .unwrap_err();
    assert_eq!(error.code, "evidence");
    assert_eq!(error.next, expected.next);
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn chain_signal_keeps_provenance_after_plan_round_trip() {
    if signing_fixture::isolated("signals::chain_signal_keeps_provenance_after_plan_round_trip") {
        return;
    }
    let r = Run::new("signals-chain-ticket");
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    adlc_evidence::not_run(&adlc_evidence::NotRun {
        repo: &r.repo,
        ticket: id,
        step: "review",
        reason: "Synthetic prior signal.",
        signals: &["unclear-request".into()],
        signer: &adlc_evidence::Signer::Unsigned,
    })
    .unwrap();
    std::fs::write(r.repo.join("README.md"), "Own docs change\n").unwrap();
    r.commit_all();
    let planned = r.call(&["done"]);
    assert_eq!(planned["step"], "plan", "{planned}");
    let original = r.saved(id)["signals"].clone();
    assert_eq!(original[0]["from"], "chain");
    for question in planned["questions"].as_array().unwrap() {
        let id = question["id"].as_str().unwrap();
        assert!(id.starts_with("not-run-"));
        assert_eq!(r.call(&["answer", id, "continue"])["ok"], true);
    }
    support::planning::write_plan(&r.repo, id);
    let id_folder = adlc_evidence::run_folder::name(id, None);
    let path = r
        .repo
        .join(format!(".adlc/changes/{id_folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["signals"] = json!([]);
    std::fs::write(&path, ticket.to_string()).unwrap();
    let questions = r.call(&["done"]);
    assert_eq!(questions["step"], "questions", "{questions}");
    let ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(ticket["signals"], original);
    let mut ticket = ticket;
    ticket["signals"][0].as_object_mut().unwrap().remove("from");
    std::fs::write(&path, ticket.to_string()).unwrap();
    // Exercise hint recovery directly; the planning check requires ticket provenance.
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let mut state = adlc_core::state::load(&repo.common_dir, id).unwrap();
    adlc_core::signals::after(
        &repo,
        &mut state,
        &adlc_core::steps::signals_fixture(),
        "questions",
        false,
    )
    .unwrap();
    assert_eq!(r.saved(id)["signals"], original);
    let approval = r.call(&["done"]);
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    assert_eq!(r.saved(id)["signals"], original);
}

#[test]
fn remote_main_and_master_fallbacks_record_start_head_and_classify_branch() {
    if signing_fixture::isolated(
        "signals::remote_main_and_master_fallbacks_record_start_head_and_classify_branch",
    ) {
        return;
    }
    for name in ["main", "master"] {
        let r = Run::new("signals-base-ref");
        let reference = format!("refs/remotes/origin/{name}");
        let (base, head) = branch_before_start(&r, &reference);
        let p = r.call(&["start", "Edit README.md"]);
        let id = p["run"].as_str().unwrap();
        let saved = r.saved(id);
        assert_eq!(saved["base"], base);
        assert_eq!(saved["baseRef"], format!("origin/{name}"));
        assert_eq!(saved["startHead"], head);
        std::fs::write(r.repo.join("README.md"), "Own change\n").unwrap();
        r.commit_all();
        let done = r.call(&["done"]);
        assert_eq!(done["step"], "plan", "{done}");
        assert!(
            r.saved(id)["signals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["id"] == "trust-root-change" && s["from"] == "diff")
        );
    }
}

#[test]
fn minimal_rejects_pre_start_commits_without_a_run_change() {
    if signing_fixture::isolated("signals::minimal_rejects_pre_start_commits_without_a_run_change")
    {
        return;
    }
    let r = Run::new("signals-pre-start-only");
    branch_before_start(&r, "refs/remotes/origin/main");
    assert!(
        adlc_conformance::test_env::git()
            .args(["branch", "-M", "main"])
            .current_dir(&r.repo)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        adlc_conformance::test_env::git()
            .args([
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main"
            ])
            .current_dir(&r.repo)
            .status()
            .unwrap()
            .success()
    );
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["refusal"]["code"], "not-ready", "{done}");
    assert_eq!(r.call(&["next"])["step"], "minimal");
    assert!(r.chain(id).is_empty());
}

#[test]
fn legacy_signals_without_base_metadata_still_load_and_run() {
    if signing_fixture::isolated("signals::legacy_signals_without_base_metadata_still_load_and_run")
    {
        return;
    }
    let r = Run::new("signals-old-base");
    let p = r.call(&["start", "Edit README.md"]);
    let id = p["run"].as_str().unwrap();
    let mut saved = r.saved(id);
    for key in ["baseRef", "startHead"] {
        saved.as_object_mut().unwrap().remove(key);
    }
    let path = r
        .repo
        .join(format!(".git/adlc-next/runs/{id}/signals.json"));
    let bytes = saved.to_string();
    std::fs::write(&path, &bytes).unwrap();
    // Seed the digest for this legacy-format fixture before any checked step.
    // Real runs without a digest must restart. This tests optional base metadata,
    // not migration or acceptance of a tampered digest.
    use sha2::{Digest, Sha256};
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let mut state = adlc_core::state::load(&repo.common_dir, id).unwrap();
    state.signals_sha256 = Some(adlc_evidence::lower_hex(&Sha256::digest(bytes.as_bytes())));
    adlc_core::state::save_atomic(&adlc_core::state::run_dir(&repo.common_dir, id), &state)
        .unwrap();
    assert_eq!(r.call(&["done"])["refusal"]["code"], "not-ready");
    std::fs::write(r.repo.join("README.md"), "Own change\n").unwrap();
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    assert!(done["step"].is_null());
}
#[test]
fn local_origin_named_branches_cannot_shadow_remote_base_candidates() {
    if signing_fixture::isolated(
        "signals::local_origin_named_branches_cannot_shadow_remote_base_candidates",
    ) {
        return;
    }
    for name in ["main", "master"] {
        let r = Run::new("signals-shadowed-base");
        let reference = format!("refs/remotes/origin/{name}");
        let (base, _) = branch_before_start(&r, &reference);
        let local = format!("origin/{name}");
        let output = adlc_conformance::test_env::git()
            .args(["branch", &local, "HEAD"])
            .current_dir(&r.repo)
            .output()
            .unwrap();
        assert!(output.status.success());
        let p = r.call(&["start", "Edit README.md"]);
        let id = p["run"].as_str().unwrap();
        assert_eq!(r.saved(id)["base"], base);
        std::fs::write(r.repo.join("README.md"), "Own change\n").unwrap();
        r.commit_all();
        let done = r.call(&["done"]);
        assert_eq!(done["step"], "plan", "{done}");
        assert!(
            r.saved(id)["signals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["id"] == "trust-root-change")
        );
    }
}
#[test]
fn builtin_docs_run_executes_static_checks_after_minimal() {
    if signing_fixture::isolated("signals::builtin_docs_run_executes_static_checks_after_minimal") {
        return;
    }
    let mut r = Run::new("signals-real-static");
    r.table = "builtin";
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    assert_eq!(r.saved(id)["steps"], json!(["minimal", "static-checks"]));
    std::fs::write(r.repo.join("README.md"), "Own docs change\n").unwrap();
    r.commit_all();
    let checked = r.call(&["done"]);
    assert_eq!(checked["step"], "static-checks", "{checked}");
    assert!(!r.repo.join(format!(".adlc/changes/{id_folder}")).exists());
    let finished = r.call(&["done"]);
    assert_eq!(finished["ok"], true, "{finished}");
    assert!(finished["step"].is_null(), "{finished}");
    assert_eq!(r.chain(id).last().unwrap()["predicate"]["step"], "minimal");
    assert_eq!(r.judge.borrow().signal_packets(), 1);
}

#[test]
fn websocket_outside_states_require_a_changed_test_file_before_build() {
    if signing_fixture::isolated(
        "signals::websocket_outside_states_require_a_changed_test_file_before_build",
    ) || !adlc_conformance::mutator::needs_node("outside states test-first")
    {
        return;
    }
    let mut r = Run::with_judge(
        "outside-states",
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"add","reason":"New behavior"},
            {"signal":"unclear-request","verdict":"none","reason":"Clear outcome"}
        ]}),
    );
    r.table = "builtin";
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"node --test test/retry.test.mjs"},"staticChecks":{"typescript/typecheck":"node --check {files}"}}"#,
    )
    .unwrap();
    std::fs::write(
        r.repo.join("retry.mjs"),
        "export const showRetry = () => false;\n",
    )
    .unwrap();
    r.commit_all();
    let started = r.call(&["start", "Show a retry while the websocket is down"]);
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let brief = started["dispatch"]["brief"].as_str().unwrap();
    assert!(brief.contains("## Outside states"), "{brief}");
    assert!(brief.contains("otherwise omit the section"), "{brief}");
    assert!(
        brief.split_whitespace().count() <= adlc_core::steps::MAX_INSTRUCTION_WORDS,
        "{brief}"
    );
    let why = r.call(&["why", "outside-dependency"]);
    assert_eq!(why["reviewers"], json!(["tests"]), "{why}");
    assert!(
        r.saved(run)["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "outside-dependency")
    );
    support::planning::write_plan(&r.repo, run);
    let path = r.repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
    let spec = "# Retry\n\n## Intent\nShow a way to retry.\n\n## Done when\nThe retry is visible while the connection is down.\n\n## Out of scope\n\n## Outside states\n- Live connection — offline: Show a retry. Test: `test/retry.test.mjs`\n- Live connection — closed: Leave the page unchanged. Cannot happen: The listener is removed on close.\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\n";
    for (invalid, next) in [
        ("src/retry.mjs", "testFiles globs"),
        ("test\\retry.test.mjs", "Use / separators"),
    ] {
        std::fs::write(&path, spec.replace("test/retry.test.mjs", invalid)).unwrap();
        r.commit_all();
        let refused = r.call(&["done"]);
        assert_eq!(refused["ok"], false, "{refused}");
        assert!(
            refused["refusal"]["next"].as_str().unwrap().contains(next),
            "{refused}"
        );
    }
    std::fs::write(path, spec).unwrap();
    r.commit_all();
    let approval = r.call(&["done"]);
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    support::signing::approve_signal_plan(&r.repo, run);
    let test_first = r.done_past_premortem();
    assert_eq!(test_first["step"], "test-first", "{test_first}");
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "outside-states", "{refused}");
    assert!(
        refused["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("testFiles globs"),
        "{refused}"
    );
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Live connection — offline"),
        "{refused}"
    );
    assert!(
        refused["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("get it approved"),
        "{refused}"
    );
    std::fs::create_dir(r.repo.join("test")).unwrap();
    std::fs::write(
        r.repo.join("test/retry.test.mjs"),
        "import assert from 'node:assert/strict';\nimport test from 'node:test';\nimport { showRetry } from '../retry.mjs';\ntest('shows a retry while offline', () => assert.equal(showRetry('offline'), true));\n",
    )
    .unwrap();
    r.commit_all();
    let built = r.call(&["done"]);
    assert_eq!(built["step"], "build", "{built}");
}

#[test]
fn outside_states_accepts_test_data_files_at_plan_and_test_first() {
    if signing_fixture::isolated(
        "signals::outside_states_accepts_test_data_files_at_plan_and_test_first",
    ) || !adlc_conformance::mutator::needs_node("outside states test data")
    {
        return;
    }
    let mut r = Run::with_judge(
        "outside-states-data",
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"add","reason":"New behavior"},
            {"signal":"unclear-request","verdict":"none","reason":"Clear outcome"}
        ]}),
    );
    r.table = "builtin";
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"node --test test/retry.test.mjs","dataFiles":["vectors/**/*.jsonl"]},"staticChecks":{"typescript/typecheck":"node --check {files}"}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(r.repo.join("test")).unwrap();
    std::fs::write(
        r.repo.join("test/retry.test.mjs"),
        "import assert from 'node:assert/strict';\nimport fs from 'node:fs';\nimport test from 'node:test';\ntest('vectors pass', () => {\n  const text = fs.readFileSync('vectors/case.jsonl', 'utf8');\n  assert.ok(!text.includes('offline-fail'));\n});\n",
    )
    .unwrap();
    std::fs::create_dir_all(r.repo.join("vectors")).unwrap();
    std::fs::write(r.repo.join("vectors/case.jsonl"), "{\"id\":\"base\"}\n").unwrap();
    r.commit_all();
    let started = r.call(&["start", "Show a retry while the websocket is down"]);
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    support::planning::write_plan(&r.repo, run);
    let path = r.repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
    let spec = "# Retry\n\n## Intent\nShow a way to retry.\n\n## Done when\nThe retry is visible while the connection is down.\n\n## Out of scope\n\n## Changed tests\n- `vectors/case.jsonl`: adds the offline vector.\n\n## Outside states\n- Live connection — offline: Show a retry. Test: `vectors/case.jsonl`\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\n";
    std::fs::write(&path, spec).unwrap();
    r.commit_all();
    let approval = r.call(&["done"]);
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    support::signing::approve_signal_plan(&r.repo, run);
    let test_first = r.done_past_premortem();
    assert_eq!(test_first["step"], "test-first", "{test_first}");
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "outside-states", "{refused}");
    std::fs::write(
        r.repo.join("vectors/case.jsonl"),
        "{\"id\":\"base\"}\n{\"id\":\"offline-fail\"}\n",
    )
    .unwrap();
    r.commit_all();
    let built = r.call(&["done"]);
    assert_eq!(built["step"], "build", "{built}");
}

#[test]
fn build_refuses_until_the_builder_records_each_premortem_item() {
    if signing_fixture::isolated(
        "signals::build_refuses_until_the_builder_records_each_premortem_item",
    ) {
        return;
    }
    let mut r = Run::with_judge(
        "premortem-cover",
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"add","reason":"New behavior"},
            {"signal":"unclear-request","verdict":"none","reason":"Clear outcome"}
        ]}),
    );
    r.table = "builtin";
    r.key.clear();
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"test":{"command":"node --test test/retry.test.mjs"}}"#,
    )
    .unwrap();
    std::fs::write(
        r.repo.join("retry.mjs"),
        "export const showRetry = () => false;\n",
    )
    .unwrap();
    r.commit_all();
    let started = r.call(&["start", "Show a retry while offline"]);
    let run = started["run"].as_str().unwrap().to_string();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, &run);
    let mut state = adlc_core::state::load(&repo.common_dir, &run).unwrap();
    state.capabilities.insert("subagents".into(), true);
    adlc_core::state::save_atomic(&dir, &state).unwrap();
    support::planning::write_plan(&r.repo, &run);
    let mut planned = r.call(&["done"]);
    if planned["step"] == "questions" {
        planned = r.call(&["done"]);
    }
    if planned["step"] == "plan-approval" {
        support::signing::approve_signal_plan(&r.repo, &run);
        planned = r.call(&["done"]);
    }
    assert_eq!(planned["dispatch"]["role"], "premortem", "{planned}");
    // The harness subagent raises two items.
    std::fs::write(
        r.repo
            .join(format!(".adlc/changes/{run_folder}/premortem.json")),
        json!({"items":[
            {"kind":"ambiguity","text":"The spec does not say when the retry hides."},
            {"kind":"failure-cause","text":"A closed connection could show the retry."}
        ]})
        .to_string(),
    )
    .unwrap();
    r.commit_all();
    let test_first = r.call(&["done"]);
    assert_eq!(test_first["step"], "test-first", "{test_first}");
    std::fs::create_dir(r.repo.join("test")).unwrap();
    std::fs::write(
        r.repo.join("test/retry.test.mjs"),
        "import assert from 'node:assert/strict';\nimport test from 'node:test';\nimport { showRetry } from '../retry.mjs';\ntest('shows a retry while offline', () => assert.equal(showRetry('offline'), true));\n",
    )
    .unwrap();
    r.commit_all();
    let build = r.call(&["done"]);
    assert_eq!(build["step"], "build", "{build}");
    let brief = build["dispatch"]["brief"].as_str().unwrap_or_default();
    assert!(brief.contains("premortem-cover.json"), "{build}");

    // Without the record, build refuses before its checks run.
    let path = format!(".adlc/changes/{run_folder}/premortem-cover.json");
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "premortem-cover", "{refused}");
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(&path),
        "{refused}"
    );
    assert!(
        refused["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains(adlc_core::premortem_step::COVER_SCHEMA),
        "{refused}"
    );
    // A record that leaves out an item refuses too.
    let covered = json!({"item":1,"status":"covered","by":"test/retry.test.mjs: shows a retry while offline"});
    std::fs::write(
        r.repo.join(&path),
        json!({"schema":"adlc.premortem-cover/1","items":[covered]}).to_string(),
    )
    .unwrap();
    r.commit_all();
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "premortem-cover", "{refused}");
    assert!(!dir.join("premortem-cover.json").exists());
    // A record for each item passes this check, and the core keeps a copy for stats.
    let record = json!({"schema":"adlc.premortem-cover/1","items":[covered,
        {"item":2,"status":"dismissed","reason":"The listener is removed on close."}]});
    std::fs::write(r.repo.join(&path), record.to_string()).unwrap();
    r.commit_all();
    let after = r.call(&["done"]);
    assert_ne!(after["refusal"]["code"], "premortem-cover", "{after}");
    let kept: Value =
        serde_json::from_slice(&std::fs::read(dir.join("premortem-cover.json")).unwrap()).unwrap();
    assert_eq!(kept, record);
    assert_eq!(adlc_core::premortem_step::acted_on(&dir), Ok(1));
}

/// Plan and approve a builtin run, and return the reply of the `done` that passes the
/// planning steps. `subagents` sets the harness capability; `keyed` keeps the gateway key.
fn past_planning(label: &str, keyed: bool, subagents: bool) -> (Run, String, Value) {
    past_planning_with(label, keyed, subagents, None)
}

/// [`past_planning`] with `config` as the committed `.adlc/config.json` of the run base.
fn past_planning_with(
    label: &str,
    keyed: bool,
    subagents: bool,
    config: Option<&str>,
) -> (Run, String, Value) {
    // With a key, the judge picks the steps: a behavior change keeps premortem.
    let mut r = Run::with_judge(
        label,
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"add","reason":"New behavior"},
            {"signal":"unclear-request","verdict":"none","reason":"Clear outcome"}
        ]}),
    );
    r.table = "builtin";
    if !keyed {
        r.key.clear();
    }
    r.configure_test_command();
    if let Some(config) = config {
        std::fs::write(r.repo.join(".adlc/config.json"), config).unwrap();
        r.commit_all();
    }
    let started = r.call(&["start", "Improve it"]);
    let id = started["run"].as_str().unwrap().to_string();
    if subagents {
        let repo = adlc_core::git::discover(&r.repo).unwrap();
        let dir = adlc_core::state::run_dir(&repo.common_dir, &id);
        let mut state = adlc_core::state::load(&repo.common_dir, &id).unwrap();
        state.capabilities.insert("subagents".into(), true);
        adlc_core::state::save_atomic(&dir, &state).unwrap();
    }
    support::planning::write_plan(&r.repo, &id);
    let mut planned = r.call(&["done"]);
    if planned["step"] == "questions" {
        planned = r.call(&["done"]);
    }
    if planned["step"] == "plan-approval" {
        support::signing::approve_signal_plan(&r.repo, &id);
        planned = r.call(&["done"]);
    }
    (r, id, planned)
}

#[test]
fn one_done_after_approval_names_the_premortem_subagent() {
    if signing_fixture::isolated("signals::one_done_after_approval_names_the_premortem_subagent") {
        return;
    }
    // A gateway key does not change the route: the harness subagent runs the premortem.
    for keyed in [false, true] {
        let (r, id, opened) =
            past_planning(&format!("premortem-opens-dispatch-{keyed}"), keyed, true);
        // The done that passes approval also runs premortem: its reply holds the dispatch.
        assert_eq!(opened["step"], "premortem", "{opened}");
        assert_eq!(opened["dispatch"]["role"], "premortem", "{opened}");
        let instruction = opened["instruction"].as_str().unwrap();
        assert!(
            instruction.contains("A harness subagent runs the premortem"),
            "{opened}"
        );
        let repo = adlc_core::git::discover(&r.repo).unwrap();
        let dir = adlc_core::state::run_dir(&repo.common_dir, &id);
        assert!(dir.join("premortem-packet.txt").is_file());
        // Without premortem.specExamples, the packet asks for no examples.
        let packet = std::fs::read_to_string(dir.join("premortem-packet.txt")).unwrap();
        assert!(!packet.contains("\"examples\""), "{packet}");
        assert!(
            !r.stub
                .requests()
                .iter()
                .any(|request| request.body.contains("Act as premortem")),
            "keyed {keyed}: the core made a premortem call"
        );
    }
    // With premortem.specExamples "shadow", the packet asks for spec examples. The core stores
    // valid ones apart from the items, and counts them; invalid ones never block the step.
    let item =
        json!({"kind":"ambiguity","text":"The spec does not say what an empty export holds."});
    let example = json!({"line":1,"given":"The list is empty.","result":"The spec does not say.","decided":false});
    for (label, examples, stored) in [
        ("valid", json!([example]), true),
        ("invalid", json!([{"line":0}]), false),
    ] {
        let config =
            r#"{"test":{"command":"git status --short"},"premortem":{"specExamples":"shadow"}}"#;
        let (r, id, opened) = past_planning_with(
            &format!("premortem-shadow-{label}"),
            false,
            true,
            Some(config),
        );
        assert_eq!(opened["step"], "premortem", "{opened}");
        let repo = adlc_core::git::discover(&r.repo).unwrap();
        let dir = adlc_core::state::run_dir(&repo.common_dir, &id);
        let packet = std::fs::read_to_string(dir.join("premortem-packet.txt")).unwrap();
        assert!(packet.contains("\"examples\""), "{packet}");
        let folder = opened["folder"].as_str().unwrap();
        let answer = format!(".adlc/changes/{folder}/premortem.json");
        std::fs::write(
            r.repo.join(&answer),
            json!({"items":[item.clone()],"examples":examples}).to_string(),
        )
        .unwrap();
        signing_fixture::git(&r.repo, &["add", "--", &answer]);
        signing_fixture::git(
            &r.repo,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Premortem",
                "--",
                &answer,
            ],
        );
        let passed = r.call(&["done"]);
        assert_eq!(passed["step"], "test-first", "{label}: {passed}");
        let kept = std::fs::read_to_string(dir.join("premortem.json")).unwrap();
        assert!(!kept.contains("examples"), "{label}: {kept}");
        assert!(kept.contains("empty export"), "{label}: {kept}");
        assert_eq!(dir.join("spec-examples.json").is_file(), stored, "{label}");
        let spend = std::fs::read_to_string(dir.join("spend.jsonl")).unwrap();
        let want = if stored {
            "\"items\":1"
        } else {
            "\"items\":null"
        };
        assert!(
            spend
                .lines()
                .any(|line| line.contains("\"check\":\"spec-examples\"") && line.contains(want)),
            "{label}: {spend}"
        );
    }
}

#[test]
fn one_done_after_approval_passes_premortem_without_subagents() {
    if signing_fixture::isolated(
        "signals::one_done_after_approval_passes_premortem_without_subagents",
    ) {
        return;
    }
    let (_r, _, opened) = past_planning("premortem-passes-inline", false, false);
    assert_eq!(opened["step"], "test-first", "{opened}");
}

#[test]
fn test_first_brief_names_the_core_copy_of_the_premortem_items() {
    if signing_fixture::isolated(
        "signals::test_first_brief_names_the_core_copy_of_the_premortem_items",
    ) {
        return;
    }
    let (r, id, opened) = past_planning("premortem-brief-path", false, false);
    assert_eq!(opened["step"], "test-first", "{opened}");
    let brief = opened["dispatch"]["brief"].as_str().unwrap();
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let kept = adlc_core::state::run_dir(&repo.common_dir, &id).join("premortem.json");
    // The brief names the file that the core keeps, and says that it is the core's copy.
    assert!(kept.is_file(), "{}", kept.display());
    // The brief shows the path in its text form (contract section 2): `/` below the repository.
    assert_eq!(repo.common_dir.file_name().unwrap(), ".git");
    let shown = support::run_file_text(repo.common_dir.parent().unwrap(), &id, "premortem.json");
    assert!(
        brief.contains(&format!("If the core's copy `{shown}` exists")),
        "{brief}"
    );
}

#[test]
fn builtin_behavior_run_uses_real_build_steps_and_checks_test_first() {
    if signing_fixture::isolated(
        "signals::builtin_behavior_run_uses_real_build_steps_and_checks_test_first",
    ) {
        return;
    }
    let mut r = Run::new("signals-real-build");
    r.table = "builtin";
    r.key.clear();
    r.configure_test_command();
    let started = r.call(&["start", "Improve it"]);
    let id = started["run"].as_str().unwrap();
    let saved = r.saved(id);
    assert_eq!(
        saved["steps"],
        json!([
            "plan",
            "questions",
            "plan-approval",
            "premortem",
            "test-first",
            "build",
            "static-checks",
            "mutation",
            "review"
        ])
    );
    for step in ["test-first", "build", "static-checks", "mutation", "review"] {
        assert!(
            !saved["notRun"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["step"] == step)
        );
    }
    support::planning::write_plan(&r.repo, id);
    assert_eq!(r.call(&["done"])["step"], "questions");
    let approval = r.call(&["done"]);
    assert_eq!(approval["step"], "plan-approval");
    r.call(&[
        "answer",
        approval["questions"][0]["id"].as_str().unwrap(),
        "approve",
    ]);
    let test_first = r.done_past_premortem();
    assert_eq!(test_first["step"], "test-first", "{test_first}");
    assert_eq!(
        test_first["questions"],
        Value::Null,
        "builtin mutation and review must not create unavailable-step questions: {test_first}"
    );
    r.commit_all();
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("No test file changed"),
        "{refused}"
    );
}
#[test]
fn builtin_trust_run_builds_without_requiring_a_test_first_step() {
    if signing_fixture::isolated(
        "signals::builtin_trust_run_builds_without_requiring_a_test_first_step",
    ) {
        return;
    }
    let mut r = Run::new("signals-real-trust-build");
    r.table = "builtin";
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        r#"{"test":{"command":"git --version"}}"#,
    )
    .unwrap();
    for args in [
        vec!["add", "."],
        vec!["commit", "--quiet", "-m", "Fixture checks"],
    ] {
        assert!(
            adlc_conformance::test_env::git()
                .args(args)
                .current_dir(&r.repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let started = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    support::planning::write_plan(&r.repo, id);
    let dir = r.repo.join(format!(".adlc/changes/{id_folder}"));
    let path = dir.join("ticket.json");
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["signals"] = json!([]);
    std::fs::write(path, ticket.to_string()).unwrap();
    std::fs::write(
        dir.join("spec.md"),
        support::planning::SPEC.replace("cargo test", "git version"),
    )
    .unwrap();
    std::fs::write(r.repo.join("README.md"), "Own docs change\n").unwrap();
    let approval = r.call(&["done"]);
    r.call(&[
        "answer",
        approval["questions"][0]["id"].as_str().unwrap(),
        "approve",
    ]);
    let build = r.call(&["done"]);
    assert_eq!(build["step"], "build", "{build}");
    assert_eq!(
        r.saved(id)["steps"],
        json!([
            "plan",
            "plan-approval",
            "build",
            "static-checks",
            "review",
            "second-opinion"
        ])
    );
    r.commit_all();
    let checked = r.call(&["done"]);
    assert_eq!(checked["step"], "static-checks", "{checked}");
    // A deep run is reviewed before its second opinion (contract §6).
    assert_eq!(r.call(&["done"])["step"], "review");
    // The security reviewer answers with no finding.
    let dispatched = r.call(&["done"]);
    assert_eq!(
        dispatched["dispatch"]["role"], "reviewer.security",
        "{dispatched}"
    );
    for path in dispatched["mayWrite"].as_array().unwrap() {
        std::fs::write(
            r.repo.join(path.as_str().unwrap()),
            json!({"findings": [], "complete": true}).to_string(),
        )
        .unwrap();
    }
    r.commit_all();
    let reviewed = r.call(&["done"]);
    assert_eq!(reviewed["step"], "second-opinion", "{reviewed}");
    r.key.clear(); // Exercise the owner acknowledgement when no provider key is available.
    let waiting = r.call(&["done"]);
    assert_eq!(waiting["waitingFor"], "owner", "{waiting}");
    assert_eq!(waiting["questions"][0]["id"], "not-run-second-opinion");
    let chain = r.chain(id);
    let statement = &chain.last().unwrap()["predicate"];
    assert_eq!(statement["step"], "second-opinion");
    assert_eq!(statement["result"], "not-run");
    assert!(!statement["reason"].as_str().unwrap().trim().is_empty());
    r.call(&["answer", "not-run-second-opinion", "continue"]);
    let finished = r.call(&["done"]);
    assert_eq!(finished["ok"], true, "{finished}");
    assert!(finished["step"].is_null(), "{finished}");
    assert_eq!(
        r.chain(id).last().unwrap()["predicate"]["step"],
        "certificate"
    );
}
#[test]
fn not_run_and_closing_statements_use_the_default_git_signer() {
    if signing_fixture::isolated(
        "signals::not_run_and_closing_statements_use_the_default_git_signer",
    ) {
        return;
    }
    let r = Run::new("signals-signed-chain");
    let started = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let id = started["run"].as_str().unwrap().to_owned();
    std::fs::write(r.repo.join("README.md"), "Own docs change\n").unwrap();
    r.finish(started);
    let entries = adlc_evidence::read_chain(&r.repo, &id).unwrap();
    let report = adlc_evidence::check_chain(
        &r.repo,
        &id,
        &adlc_evidence::Verify::AllowedSigners(r.repo.join(".git/synthetic-allowed-signers")),
    )
    .unwrap();
    assert!(report.signed);
    for (commit, bytes) in &entries {
        assert!(adlc_evidence::has_signature(&r.repo, commit).unwrap());
        let statement: Value = serde_json::from_slice(bytes).unwrap();
        let actor = adlc_evidence::actor(&r.repo, commit).unwrap();
        assert_eq!(
            actor,
            if statement["predicate"]["step"] == "plan-approval" {
                "person"
            } else {
                "run"
            }
        );
    }
    let chain = r.chain(&id);
    assert!(chain.iter().any(
        |s| s["predicate"]["step"] == "second-opinion" && s["predicate"]["result"] == "not-run"
    ));
    assert_eq!(chain.last().unwrap()["predicate"]["step"], "certificate");
    assert!(
        chain.last().unwrap()["predicate"]["signals"]
            .as_array()
            .unwrap()
            .contains(&json!("trust-root-change"))
    );
}

#[test]
fn failed_not_run_signing_falls_back_to_unsigned_with_a_notice() {
    if signing_fixture::isolated(
        "signals::failed_not_run_signing_falls_back_to_unsigned_with_a_notice",
    ) {
        return;
    }
    let r = Run::new("signals-signing-fallback");
    let output = adlc_conformance::test_env::git()
        .args(["config", "user.signingkey"])
        .arg(r.repo.join("missing-signing-key"))
        .current_dir(&r.repo)
        .output()
        .unwrap();
    assert!(output.status.success());
    let config = std::fs::read(r.repo.join(".git/config")).unwrap();
    let reply = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        reply["notice"]
            .as_str()
            .is_some_and(|notice| notice.contains("Git could not sign")),
        "{reply}"
    );
    let refs = adlc_conformance::test_env::git()
        .args(["for-each-ref", "--format=%(objectname)", "refs/adlc/cert/"])
        .current_dir(&r.repo)
        .output()
        .unwrap();
    assert!(refs.status.success());
    let tip = String::from_utf8(refs.stdout).unwrap();
    let tip = tip.trim();
    assert!(!tip.is_empty(), "the statement is written");
    assert!(adlc_evidence::signing_fell_back(&r.repo, tip).unwrap());
    assert!(!adlc_evidence::has_signature(&r.repo, tip).unwrap());
    assert_eq!(
        std::fs::read(r.repo.join(".git/config")).unwrap(),
        config,
        "the core changes no git config"
    );
}
/// A run that git signs without a key is never certified, so `start` says so at once
/// (contract §12, "Signing").
#[test]
fn start_names_a_run_that_git_cannot_sign() {
    if signing_fixture::isolated("signals::start_names_a_run_that_git_cannot_sign") {
        return;
    }
    for (row, key) in [("no key", Some("")), ("key", None)] {
        let r = Run::new("signals-start-no-key");
        if let Some(key) = key {
            let status = adlc_conformance::test_env::git()
                .args(["config", "user.signingkey", key])
                .current_dir(&r.repo)
                .status()
                .unwrap();
            assert!(status.success());
        }
        let reply = r.call(&["start", "Edit README.md"]);
        assert_eq!(reply["ok"], true, "{row}: {reply}");
        let warned = reply["notice"]
            .as_str()
            .is_some_and(|notice| notice.contains("this run will not be certified"));
        assert_eq!(warned, key.is_some(), "{row}: {reply}");
    }
}
#[test]
fn behavior_change_cannot_skip_test_first_by_editing_the_ticket() {
    if signing_fixture::isolated(
        "signals::behavior_change_cannot_skip_test_first_by_editing_the_ticket",
    ) {
        return;
    }
    let mut r = Run::new("signals-core-owned-tests");
    r.table = "builtin";
    r.key.clear();
    r.configure_test_command();
    let started = r.call(&["start", "Improve it"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    support::planning::write_plan(&r.repo, id);
    assert_eq!(r.call(&["done"])["step"], "questions");
    let approval = r.call(&["done"]);
    r.call(&[
        "answer",
        approval["questions"][0]["id"].as_str().unwrap(),
        "approve",
    ]);
    let opened = r.call(&["done"]);
    assert_eq!(opened["step"], "test-first");
    assert_eq!(opened["questions"], Value::Null, "{opened}");
    let ticket_path = r
        .repo
        .join(format!(".adlc/changes/{id_folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&ticket_path).unwrap()).unwrap();
    ticket["tests"] = json!({"required":false,"skipReason":"trust me"});
    let edited = ticket.to_string();
    std::fs::write(&ticket_path, &edited).unwrap();
    assert_eq!(r.call(&["done"])["refusal"]["code"], "uncommitted-changes");
    r.commit_all();
    let reply = r.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("ticket.json"),
        "{reply}"
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains(&format!("Restore .adlc/changes/{id_folder}/ticket.json")),
        "{reply}"
    );
    assert_eq!(r.call(&["next"])["step"], "test-first");
    assert_eq!(std::fs::read_to_string(ticket_path).unwrap(), edited);
    assert!(
        !r.repo
            .join(format!(".git/adlc-next/runs/{id}/frozen.json"))
            .exists()
    );
}
#[test]
fn minimal_static_checks_accept_a_later_docs_edit_without_a_plan() {
    if signing_fixture::isolated(
        "signals::minimal_static_checks_accept_a_later_docs_edit_without_a_plan",
    ) {
        return;
    }
    let mut r = Run::new("signals-minimal-static-retry");
    r.table = "builtin";
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    std::fs::write(r.repo.join("README.md"), "First change\n").unwrap();
    r.commit_all();
    assert_eq!(r.call(&["done"])["step"], "static-checks");
    std::fs::write(r.repo.join("README.md"), "Second change\n").unwrap();
    r.commit_all();
    let reply = r.call(&["done"]);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    // No plan: the run folder holds only the run record, with the stats of the finish.
    let folder = r.repo.join(format!(".adlc/changes/{id_folder}"));
    let mut names: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["run-record.json"]);
    assert_eq!(r.chain(id).last().unwrap()["predicate"]["step"], "minimal");
    assert_eq!(r.judge.borrow().signal_packets(), 1);
}

#[test]
fn minimal_static_checks_escalate_a_later_code_edit_instead_of_finishing() {
    if signing_fixture::isolated(
        "signals::minimal_static_checks_escalate_a_later_code_edit_instead_of_finishing",
    ) {
        return;
    }
    let mut r = Run::new("signals-minimal-static-code");
    r.table = "builtin";
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    assert_eq!(
        started["sizeNotices"],
        json!([
            "🚦 **This run is quick:** no plan step. The agent makes the change, then the checks run."
        ]),
        "{started}"
    );
    std::fs::write(r.repo.join("README.md"), "First change\n").unwrap();
    r.commit_all();
    let unchanged = r.call(&["done"]);
    assert_eq!(unchanged["step"], "static-checks");
    assert!(unchanged.get("sizeNotices").is_none(), "{unchanged}");
    std::fs::write(r.repo.join("app.js"), "function answer() { return 42; }\n").unwrap();
    r.commit_all();
    let reply = r.call(&["done"]);
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "plan", "{reply}");
    assert_eq!(
        reply["sizeNotices"],
        json!([
            "⬆️ **This run now needs more checks: quick → full.** A person approves the plan once.\n  - **Adds:** a plan, plan approval, a premortem, a failing test first, a build step, mutation checks, review, correctness review, security review, tests review\n  - **Why?:** The run has a behavior change."
        ]),
        "{reply}"
    );
    let next = r.call(&["next"]);
    assert!(next.get("sizeNotices").is_none(), "{next}");
    let saved = r.saved(id);
    assert!(
        saved["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "behavior-change")
    );
    for step in ["plan", "test-first", "build", "static-checks", "mutation"] {
        assert!(saved["steps"].as_array().unwrap().contains(&json!(step)));
    }
    assert_eq!(r.call(&["status"])["finished"], false);
    assert!(r.chain(id).iter().all(|s| s["predicate"]["step"] != "minimal" && s["predicate"]["step"] != "certificate"));
}

#[test]
fn version_only_dependency_bump_takes_the_minimal_path() {
    if signing_fixture::isolated("signals::version_only_dependency_bump_takes_the_minimal_path") {
        return;
    }
    let mut r = Run::new("signals-dependency-bump");
    r.table = "builtin";
    let manifest = |version: &str| {
        format!("{{\n  \"name\": \"web\",\n  \"dependencies\": {{ \"vite\": \"{version}\" }}\n}}\n")
    };
    std::fs::write(r.repo.join("package.json"), manifest("7.3.6")).unwrap();
    std::fs::write(
        r.repo.join("pnpm-lock.yaml"),
        "packages:\n  /vite@7.3.6: {}\n",
    )
    .unwrap();
    r.commit_all();
    let started = r.call(&["start", "Bump vite to 7.3.8"]);
    assert_eq!(started["step"], "minimal", "{started}");
    let id = started["run"].as_str().unwrap();
    std::fs::write(r.repo.join("package.json"), manifest("7.3.8")).unwrap();
    std::fs::write(
        r.repo.join("pnpm-lock.yaml"),
        "packages:\n  /vite@7.3.8: {}\n",
    )
    .unwrap();
    r.commit_all();
    let reply = r.call(&["done"]);
    assert_eq!(reply["ok"], true, "{reply}");
    // The bump stays on the minimal path, as a typo does: no plan, no build, no failing test.
    assert_ne!(reply["step"], "plan", "{reply}");
    let saved = r.saved(id);
    let ids: Vec<_> = saved["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["dependency-change"], "{saved}");
    let steps = saved["steps"].as_array().unwrap();
    for step in ["minimal", "advisory-check"] {
        assert!(steps.contains(&json!(step)), "{saved}");
    }
    for step in ["plan", "build", "test-first", "mutation", "review"] {
        assert!(!steps.contains(&json!(step)), "{saved}");
    }
    // The checks of the committed change follow, then the run closes with a certificate.
    assert_eq!(reply["step"], "static-checks", "{reply}");
    let reply = r.call(&["done"]);
    assert_eq!(reply["step"], "advisory-check", "{reply}");
    let reply = r.call(&["done"]);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    let chain = r.chain(id);
    let written: Vec<_> = chain
        .iter()
        .map(|s| s["predicate"]["step"].clone())
        .collect();
    assert_eq!(written, [json!("static-checks"), json!("certificate")]);
    assert_eq!(
        chain[1]["predicate"]["signals"],
        json!(["dependency-change"]),
        "{}",
        chain[1]
    );
    // A minimal run has no decision, but its branch still gets a record with the run's stats.
    let folder = signing_fixture::git(
        &r.repo,
        &["ls-tree", "-r", "--name-only", "HEAD", ".adlc/changes/"],
    );
    let files: Vec<_> = folder.lines().collect();
    assert_eq!(files.len(), 1, "{folder}");
    assert!(files[0].ends_with("/run-record.json"), "{folder}");
    let record: Value = serde_json::from_str(&signing_fixture::git(
        &r.repo,
        &["show", &format!("HEAD:{}", files[0])],
    ))
    .unwrap();
    assert_eq!(record["decisions"], json!([]), "{record}");
    assert!(record["stats"]["steps"].is_array(), "{record}");
    assert_eq!(record["level"]["start"], "quick", "{record}");
    assert_eq!(record["level"]["final"], "quick", "{record}");
    assert!(record["level"].get("changes").is_none(), "{record}");
    assert_eq!(record["level"]["diff"]["lightLines"], 50, "{record}");
    assert_eq!(
        record["level"]["gates"],
        json!({"person": 0, "policy": 0}),
        "{record}"
    );
}

#[test]
fn test_fix_stays_minimal_and_gets_the_tests_reviewer() {
    if signing_fixture::isolated("signals::test_fix_stays_minimal_and_gets_the_tests_reviewer") {
        return;
    }
    let mut r = Run::new("signals-test-fix");
    r.table = "builtin";
    let test = |text: &str| {
        format!("it('greets the reader', () => {{\n  expect(read()).toContain('{text}');\n}});\n")
    };
    std::fs::create_dir_all(r.repo.join("src")).unwrap();
    std::fs::write(r.repo.join("src/greeting.test.ts"), test("Hello there")).unwrap();
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        json!({"staticChecks": {"typescript/typecheck": "true"}}).to_string(),
    )
    .unwrap();
    r.commit_all();
    let started = r.call(&["start", "Update the greeting test to the new text"]);
    assert_eq!(started["step"], "minimal", "{started}");
    let id = started["run"].as_str().unwrap();
    std::fs::write(r.repo.join("src/greeting.test.ts"), test("Hello again")).unwrap();
    r.commit_all();
    let reply = r.call(&["done"]);
    assert_eq!(reply["ok"], true, "{reply}");
    let saved = r.saved(id);
    let ids: Vec<_> = saved["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["existing-test-change"], "{saved}");
    let steps = saved["steps"].as_array().unwrap();
    for step in ["minimal", "review"] {
        assert!(steps.contains(&json!(step)), "{saved}");
    }
    for step in ["plan", "build", "test-first", "mutation"] {
        assert!(!steps.contains(&json!(step)), "{saved}");
    }
    assert_eq!(reply["step"], "static-checks", "{reply}");
    let reply = r.call(&["done"]);
    assert_eq!(reply["step"], "review", "{reply}");
    // Only the tests reviewer reads the change. A run without a plan reviews the diff alone.
    let reply = r.call(&["done"]);
    assert_eq!(reply["dispatch"]["role"], "reviewer.tests", "{reply}");
    let answer = r.repo.join(reply["mayWrite"][0].as_str().unwrap());
    std::fs::create_dir_all(answer.parent().unwrap()).unwrap();
    std::fs::write(
        answer,
        json!({"findings": [], "complete": true}).to_string(),
    )
    .unwrap();
    r.commit_all();
    let mut reply = r.call(&["done"]);
    for _ in 0..3 {
        if reply["step"].is_null() {
            break;
        }
        reply = r.call(&["done"]);
    }
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    let written: Vec<_> = r
        .chain(id)
        .iter()
        .map(|s| s["predicate"]["step"].clone())
        .collect();
    assert_eq!(
        written,
        [
            json!("static-checks"),
            json!("review"),
            json!("certificate")
        ]
    );
}

#[test]
fn generated_files_need_a_companion_change_to_stay_minimal() {
    if signing_fixture::isolated("signals::generated_files_need_a_companion_change_to_stay_minimal")
    {
        return;
    }
    for (with_docs, expected) in [(true, "static-checks"), (false, "plan")] {
        let mut r = Run::new("signals-generated");
        r.table = "builtin";
        std::fs::write(
            r.repo.join(".gitattributes"),
            "dist/** linguist-generated\n",
        )
        .unwrap();
        std::fs::create_dir_all(r.repo.join("dist")).unwrap();
        std::fs::write(r.repo.join("dist/bundle.js"), "export const a = 1;\n").unwrap();
        r.commit_all();
        let started = r.call(&["start", "Edit README.md"]);
        assert_eq!(started["step"], "minimal", "{started}");
        std::fs::write(r.repo.join("dist/bundle.js"), "export const a = 2;\n").unwrap();
        if with_docs {
            std::fs::write(r.repo.join("README.md"), "Regenerated the bundle\n").unwrap();
        }
        r.commit_all();
        let done = r.call(&["done"]);
        assert_eq!(done["ok"], true, "{done}");
        assert_eq!(done["step"], expected, "with docs: {with_docs}: {done}");
    }
}

#[test]
fn a_change_in_four_packages_raises_wide_change() {
    if signing_fixture::isolated("signals::a_change_in_four_packages_raises_wide_change") {
        return;
    }
    let mut r = Run::new("signals-wide");
    r.table = "builtin";
    for name in ["a", "b", "c", "d"] {
        let dir = r.repo.join(format!("packages/{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), "{}\n").unwrap();
    }
    r.commit_all();
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    for name in ["a", "b", "c", "d"] {
        std::fs::write(
            r.repo.join(format!("packages/{name}/index.js")),
            "export const answer = 42;\n",
        )
        .unwrap();
    }
    r.commit_all();
    let done = r.call(&["done"]);
    assert_eq!(done["step"], "plan", "{done}");
    let saved = r.saved(id);
    let wide = saved["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "wide-change")
        .unwrap_or_else(|| panic!("{saved}"));
    assert_eq!(wide["reason"], "The change has 4 modules (limit 3)");
    assert!(
        saved["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("review"))
    );
    assert_eq!(saved["size"], "full", "{saved}");
}

#[test]
fn minimal_static_checks_still_require_a_non_ignored_change() {
    if signing_fixture::isolated(
        "signals::minimal_static_checks_still_require_a_non_ignored_change",
    ) {
        return;
    }
    let mut r = Run::new("signals-minimal-static-empty");
    r.table = "builtin";
    r.call(&["start", "Edit README.md"]);
    std::fs::write(r.repo.join("README.md"), "First change\n").unwrap();
    r.commit_all();
    assert_eq!(r.call(&["done"])["step"], "static-checks");
    std::fs::remove_file(r.repo.join("README.md")).unwrap();
    assert_eq!(r.call(&["done"])["refusal"]["code"], "uncommitted-changes");
    r.commit_all();
    let reply = r.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("The diff is empty"),
        "{reply}"
    );
    assert_eq!(r.call(&["next"])["step"], "static-checks");
}
#[test]
fn escalated_minimal_build_is_followed_by_static_checks_on_the_final_snapshot() {
    if signing_fixture::isolated(
        "signals::escalated_minimal_build_is_followed_by_static_checks_on_the_final_snapshot",
    ) {
        return;
    }
    let Some(tools) = typescript_mutation_tools() else {
        return;
    };
    let mut r = Run::new("signals-escalation-final-static");
    r.table = "builtin";
    typescript_project(&r.repo);
    link_typescript_tools(&r.repo, &tools);
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::create_dir_all(r.repo.join("src")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        json!({
            "test": {"command":"node test-check.cjs"},
            "staticChecks": {
                "typescript/typecheck":"node static-check.cjs",
                "typescript/security-lint":"git --version"
            },
            // This run checks the mutation step after static checks, so mutation is on.
            "mutation": {"mode":"on"}
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(r.repo.join("src/app.ts"), "export const value = 0;\n").unwrap();
    std::fs::write(
        r.repo.join("test-check.cjs"),
        "require('./tests/behavior.test.ts');\n",
    )
    .unwrap();
    std::fs::write(r.repo.join("static-check.cjs"), "const fs = require('node:fs');\nconst source = fs.readFileSync('src/app.ts', 'utf8');\nif (source.includes('forbidden')) process.exit(1);\nfs.writeFileSync('.git/static-checked.txt', source);\n").unwrap();
    for args in [
        vec!["add", "."],
        vec!["commit", "--quiet", "-m", "Fixture pack checks"],
    ] {
        assert!(
            adlc_conformance::test_env::git()
                .args(args)
                .current_dir(&r.repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    std::fs::write(r.repo.join("README.md"), "Docs change\n").unwrap();
    r.commit_all();
    assert_eq!(r.call(&["done"])["step"], "static-checks");
    std::fs::write(r.repo.join("src/app.ts"), "export const value = 1;\n").unwrap();
    r.commit_all();
    let escalated = r.call(&["done"]);
    assert_eq!(escalated["ok"], true, "{escalated}");
    assert_eq!(escalated["step"], "plan");
    assert_eq!(
        r.saved(id)["steps"],
        json!([
            "minimal",
            "static-checks",
            "plan",
            "plan-approval",
            "premortem",
            "test-first",
            "build",
            "static-checks",
            "mutation",
            "review"
        ])
    );
    let marker = r.repo.join(".git/static-checked.txt");
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        "export const value = 1;\n"
    );
    assert_eq!(escalated["questions"], Value::Null, "{escalated}");
    support::planning::write_plan(&r.repo, id);
    let spec_path = r.repo.join(format!(".adlc/changes/{id_folder}/spec.md"));
    std::fs::write(
        spec_path,
        support::planning::SPEC.replace("cargo test", "git --version"),
    )
    .unwrap();
    // The escalated run is full, so a person approves its plan (contract §6).
    let approval = r.call(&["done"]);
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    support::signing::approve_signal_plan(&r.repo, id);
    assert_eq!(r.done_past_premortem()["step"], "test-first");
    std::fs::create_dir_all(r.repo.join("tests")).unwrap();
    std::fs::write(r.repo.join("tests/behavior.test.ts"), "const assert = require('node:assert/strict');\nconst { value } = require('../src/app.ts');\nassert.equal(value, 42);\n").unwrap();
    r.commit_all();
    let built = r.call(&["done"]);
    assert_eq!(built["step"], "build", "{built}");
    std::fs::write(r.repo.join("src/app.ts"), "export const value = 42;\n").unwrap();
    r.commit_all();
    let checked = r.call(&["done"]);
    assert_eq!(checked["step"], "static-checks", "{checked}");
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        "export const value = 1;\n"
    );
    let mutated = r.call(&["done", "--step", "static-checks"]);
    assert_eq!(mutated["ok"], true, "{mutated}");
    assert_eq!(mutated["step"], "mutation", "{mutated}");
    assert_eq!(
        std::fs::read_to_string(marker).unwrap(),
        "export const value = 42;\n"
    );
    let reviewed = r.call(&["done", "--step", "mutation"]);
    assert_eq!(reviewed["ok"], true, "{reviewed}");
    assert_eq!(reviewed["step"], "review", "{reviewed}");
    assert!(
        r.repo
            .join(format!(".git/adlc-next/runs/{id}/mutation/result.json"))
            .is_file()
    );
    r.key.clear(); // Use harness answers instead of a live review provider.
    let mut finished = r.call(&["done"]);
    while finished["dispatch"]["role"]
        .as_str()
        .is_some_and(|role| role.starts_with("reviewer."))
    {
        // The round names every reviewer at once; they all answer before `done`.
        for path in finished["mayWrite"].as_array().unwrap() {
            std::fs::write(
                r.repo.join(path.as_str().unwrap()),
                r#"{"findings":[],"complete":true}"#,
            )
            .unwrap();
        }
        r.commit_all();
        finished = r.call(&["done"]);
    }
    assert_eq!(
        r.chain(id)
            .iter()
            .find(|s| s["predicate"]["step"] == "review")
            .unwrap()["predicate"]["result"],
        "pass"
    );
    assert_eq!(finished["ok"], true, "{finished}");
    assert!(finished["step"].is_null(), "{finished}");
    assert_eq!(
        r.chain(id).last().unwrap()["predicate"]["step"],
        "certificate"
    );
    assert!(
        r.saved(id)["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "behavior-change")
    );
}
#[test]
fn sensitive_code_added_after_build_keeps_one_test_first_and_reaches_certificate() {
    if signing_fixture::isolated(
        "signals::sensitive_code_added_after_build_keeps_one_test_first_and_reaches_certificate",
    ) {
        return;
    }
    let Some(tools) = typescript_mutation_tools() else {
        return;
    };
    let (mut r, id) = late_sensitive_build_fixture("signals-late-sensitive");
    link_typescript_tools(&r.repo, &tools);
    let id = id.as_str();
    assert_eq!(
        signing_fixture::git(&r.repo, &["status", "--porcelain"]),
        ""
    );
    // The fixture leaves static-checks open after the late signal.
    assert_eq!(r.call(&["next"])["step"], "static-checks");
    assert_eq!(r.call(&["done"])["step"], "mutation");
    assert_eq!(r.call(&["done"])["step"], "review");
    r.key.clear(); // Review runs through the harness; second opinion stays separate.
    let mut reviewed = r.call(&["done"]);
    while reviewed["dispatch"]["role"]
        .as_str()
        .is_some_and(|role| role.starts_with("reviewer."))
    {
        // The round names every reviewer at once; they all answer before `done`.
        for path in reviewed["mayWrite"].as_array().unwrap() {
            std::fs::write(
                r.repo.join(path.as_str().unwrap()),
                r#"{"findings":[],"complete":true}"#,
            )
            .unwrap();
        }
        r.commit_all();
        reviewed = r.call(&["done"]);
    }
    assert_eq!(r.chain(id).last().unwrap()["predicate"]["result"], "pass");
    assert_eq!(reviewed["step"], "second-opinion");
    let waiting = r.call(&["done"]);
    assert_eq!(waiting["waitingFor"], "owner", "{waiting}");
    assert_eq!(waiting["questions"][0]["id"], "not-run-second-opinion");
    let chain = r.chain(id);
    let statement = &chain.last().unwrap()["predicate"];
    assert_eq!(statement["step"], "second-opinion");
    assert_eq!(statement["result"], "not-run");
    assert!(!statement["reason"].as_str().unwrap().trim().is_empty());
    r.call(&["answer", "not-run-second-opinion", "continue"]);
    let finished = r.call(&["done"]);
    assert_eq!(finished["ok"], true, "{finished}");
    assert!(finished["step"].is_null(), "{finished}");
    assert_eq!(
        r.chain(id).last().unwrap()["predicate"]["step"],
        "certificate"
    );
    assert_eq!(
        r.saved(id)["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|step| **step == "test-first")
            .count(),
        1
    );
}

fn typescript_mutation_tools() -> Option<PathBuf> {
    if !adlc_conformance::mutator::needs_node("typescript signal mutation") {
        return None;
    }
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/typescript/test-repo");
    if !fixture.join("node_modules/typescript/bin/tsc").is_file() {
        adlc_conformance::test_env::skip(
            "typescript signal mutation",
            "the TypeScript fixture dependencies",
            "Run npm ci in conformance/packs/typescript/test-repo.",
        );
        return None;
    }
    Some(fixture.join("node_modules").canonicalize().unwrap())
}

fn typescript_project(repo: &Path) {
    std::fs::write(repo.join(".gitignore"), "/node_modules\n").unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../conformance/packs/typescript/test-repo/tsconfig.json"),
        repo.join("tsconfig.json"),
    )
    .unwrap();
}

fn link_typescript_tools(repo: &Path, tools: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(tools, repo.join("node_modules")).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(repo.join("node_modules"))
            .arg(tools)
            .status()
            .unwrap()
            .success()
    );
}

/// The name of the template of [`late_sensitive_build_fixture`]. The build copies
/// `tsconfig.json` from the TypeScript fixture at run time, so its content is part of the name.
fn late_sensitive_template_name() -> String {
    use std::hash::{Hash, Hasher};
    let tsconfig = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance/packs/typescript/test-repo/tsconfig.json");
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::fs::read(&tsconfig).unwrap().hash(&mut hasher);
    format!("late-sensitive-{:016x}", hasher.finish())
}

fn late_sensitive_build_fixture(label: &str) -> (Run, String) {
    let answer = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"add","reason":"changes a result"},
        {"signal":"unclear-request","verdict":"none","reason":"clear"}
    ]});
    let name = late_sensitive_template_name();
    let (r, note) = Run::prepared(&name, label, "builtin", vec![answer.clone()], || {
        let mut r = Run::with_judge("signals-late-sensitive-template", answer);
        r.table = "builtin";
        typescript_project(&r.repo);
        std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
        std::fs::create_dir_all(r.repo.join("src/sensitive")).unwrap();
        std::fs::write(r.repo.join(".adlc/config.json"), json!({
            "signals":{"sensitive-code":{"paths":["src/sensitive/**"]}},
            "test":{"command":"node test-check.cjs"},
            "staticChecks":{"typescript/typecheck":"git --version","typescript/security-lint":"git --version"}
        }).to_string()).unwrap();
        std::fs::write(
            r.repo.join("src/sensitive/app.ts"),
            "export const value = 0;\n",
        )
        .unwrap();
        std::fs::write(
            r.repo.join("test-check.cjs"),
            "require('./tests/behavior.test.ts');\n",
        )
        .unwrap();
        for args in [
            vec!["add", "."],
            vec!["commit", "--quiet", "-m", "Fixture sensitive paths"],
        ] {
            assert!(
                adlc_conformance::test_env::git()
                    .args(args)
                    .current_dir(&r.repo)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let started = r.call(&["start", "Change the result"]);
        let id = started["run"].as_str().unwrap();
        let id_folder = adlc_evidence::run_folder::name(id, None);
        support::planning::write_plan(&r.repo, id);
        // The plan does not foresee the sensitive file: a scope that covers it raises the signal at plan.
        let ticket = r
            .repo
            .join(format!(".adlc/changes/{id_folder}/ticket.json"));
        let mut planned: Value = serde_json::from_slice(&std::fs::read(&ticket).unwrap()).unwrap();
        planned["scope"] = json!(["tests/**"]);
        std::fs::write(&ticket, planned.to_string()).unwrap();
        let spec = r.repo.join(format!(".adlc/changes/{id_folder}/spec.md"));
        std::fs::write(
            spec,
            support::planning::SPEC.replace("cargo test", "git --version"),
        )
        .unwrap();
        let approval = r.call(&["done"]);
        assert_eq!(approval["step"], "plan-approval", "{approval}");
        support::signing::approve_signal_plan(&r.repo, id);
        let opened = r.done_past_premortem();
        assert_eq!(opened["step"], "test-first", "{opened}");
        assert_eq!(opened["questions"], Value::Null, "{opened}");
        std::fs::create_dir_all(r.repo.join("tests")).unwrap();
        std::fs::write(r.repo.join("tests/behavior.test.ts"), "const assert = require('node:assert/strict');\nconst { value } = require('../src/sensitive/app.ts');\nassert.equal(value, 42);\n").unwrap();
        r.commit_all();
        assert_eq!(r.call(&["done"])["step"], "build");
        std::fs::write(
            r.repo.join("src/sensitive/app.ts"),
            "export const value = 42;\n",
        )
        .unwrap();
        r.commit_all();
        // The approval of the same plan carries over: the late signal adds its steps and asks
        // no new approval (contract §5, "Signals after approval").
        let late = r.call(&["done"]);
        assert_eq!(late["step"], "static-checks", "{late}");
        let saved = r.saved(id);
        assert_eq!(
            saved["steps"],
            json!([
                "plan",
                "plan-approval",
                "premortem",
                "test-first",
                "build",
                "static-checks",
                "mutation",
                "review",
                "second-opinion"
            ]),
            "{saved}"
        );
        assert!(
            saved["signals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|signal| signal["id"] == "sensitive-code")
        );
        // Only a not-run question can wait: no approval opens.
        for question in late["questions"].as_array().into_iter().flatten() {
            let id = question["id"].as_str().unwrap();
            assert!(id.starts_with("not-run-"), "{late}");
            r.call(&["answer", id, "continue"]);
        }
        (r, json!(id.to_owned()))
    });
    (r, note.as_str().unwrap().to_owned())
}

fn assert_current_ticket_seal(r: &Run, id: &str) {
    let id_folder = adlc_evidence::run_folder::name(id, None);
    let state = r.repo.join(format!(".git/adlc-next/runs/{id}"));
    let path = format!(".adlc/changes/{id_folder}/ticket.json");
    let actual = adlc_packs::test_record::freeze(&r.repo, std::slice::from_ref(&path)).unwrap();
    let record: Value =
        serde_json::from_slice(&std::fs::read(state.join("ticket-seal.json")).unwrap()).unwrap();
    assert_eq!(record["path"], path);
    assert_eq!(
        record["sha256"], actual.files[0].sha256,
        "the locked planning ticket keeps its accepted whole-file seal"
    );
    assert_eq!(record["frozen"], true);
}

fn assert_ticket_edit_refused(r: &Run, id: &str) {
    let id_folder = adlc_evidence::run_folder::name(id, None);
    let before = r.saved(id);
    let reply = r.call(&["done"]);
    assert_eq!(reply["refusal"]["code"], "not-ready", "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains(&format!("Restore .adlc/changes/{id_folder}/ticket.json")),
        "{reply}"
    );
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("keeps its ticket as sealed"),
        "{reply}"
    );
    assert_eq!(
        r.saved(id),
        before,
        "refusal cannot revise scheduled signals or steps"
    );
    // The refusal keeps the step that was open: static-checks after the late signal.
    assert_eq!(r.call(&["next"])["step"], "static-checks");
}

#[test]
fn planner_run_fields_are_normalized_against_core_state_not_the_draft() {
    if signing_fixture::isolated(
        "signals::planner_run_fields_are_normalized_against_core_state_not_the_draft",
    ) {
        return;
    }
    let r = Run::new("signals-draft-normalization");
    let started = r.call(&["start", "Edit .github/workflows/ci.yml"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    for q in started["questions"].as_array().unwrap() {
        r.call(&["answer", q["id"].as_str().unwrap(), "continue"]);
    }
    support::planning::write_plan(&r.repo, id);
    let path = r
        .repo
        .join(format!(".adlc/changes/{id_folder}/ticket.json"));
    let mut draft: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        draft["tests"]["required"], true,
        "exercise the original planner fixture"
    );
    draft["steps"] = json!(["plan", "test-first", "mutation", "extra-draft-step"]);
    draft["signals"] =
        json!([{"id":"unknown-draft-signal","from":"request","reason":"draft only"}]);
    std::fs::write(&path, draft.to_string()).unwrap();
    let approval = r.call(&["done"]);
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    let normalized: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(normalized["steps"], r.saved(id)["steps"]);
    assert_eq!(normalized["signals"], r.saved(id)["signals"]);
    assert_eq!(normalized["tests"]["required"], false);
    assert_eq!(normalized["title"], draft["title"]);
}

#[test]
fn scope_edit_after_approval_is_refused_before_test_first_can_freeze_it() {
    if signing_fixture::isolated(
        "signals::scope_edit_after_approval_is_refused_before_test_first_can_freeze_it",
    ) {
        return;
    }
    let mut r = Run::new("signals-approved-scope");
    r.table = "builtin";
    r.key.clear();
    let config_path = r.repo.join(".adlc/config.json");
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let mut config = json!({});
    config["test"] = json!({"command":support::file_check(".git/green")});
    std::fs::write(config_path, config.to_string()).unwrap();
    for args in [
        vec!["add", "."],
        vec!["commit", "--quiet", "-m", "Fixture test command"],
    ] {
        assert!(
            adlc_conformance::test_env::git()
                .args(args)
                .current_dir(&r.repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let started = r.call(&["start", "Improve it"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    support::planning::write_plan(&r.repo, id);
    assert_eq!(r.call(&["done"])["step"], "questions");
    let approval = r.call(&["done"]);
    r.call(&[
        "answer",
        approval["questions"][0]["id"].as_str().unwrap(),
        "approve",
    ]);
    let opened = r.call(&["done"]);
    assert_eq!(opened["step"], "test-first", "{opened}");
    assert_eq!(opened["questions"], Value::Null, "{opened}");
    std::fs::create_dir_all(r.repo.join("tests")).unwrap();
    std::fs::write(
        r.repo.join("tests/new.rs"),
        "// Synthetic red-test marker.\n",
    )
    .unwrap();
    let path = r
        .repo
        .join(format!(".adlc/changes/{id_folder}/ticket.json"));
    let mut draft: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    draft["scope"] = json!(["unapproved/**"]);
    std::fs::write(path, draft.to_string()).unwrap();
    r.commit_all();
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    assert!(
        refused["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains(&format!("Restore .adlc/changes/{id_folder}/ticket.json")),
        "{refused}"
    );
    assert!(
        !r.repo
            .join(format!(".git/adlc-next/runs/{id}/frozen.json"))
            .exists()
    );
}

#[test]
fn agent_edit_after_test_first_cannot_disable_mutation() {
    if signing_fixture::isolated("signals::agent_edit_after_test_first_cannot_disable_mutation") {
        return;
    }
    let (r, id) = late_sensitive_build_fixture("signals-late-sensitive-edit");
    let template = if cfg!(unix) {
        Some(Run::template(&late_sensitive_template_name()))
    } else {
        None
    };
    let before = template.as_ref().map(|path| crate::template::digest(path));
    let id_folder = adlc_evidence::run_folder::name(&id, None);
    assert_current_ticket_seal(&r, &id);
    let path = r
        .repo
        .join(format!(".adlc/changes/{id_folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["tests"] = json!({"required":false,"skipReason":"Attempted late skip"});
    std::fs::write(path, ticket.to_string()).unwrap();
    r.commit_all();
    assert_ticket_edit_refused(&r, &id);
    if let Some(path) = template {
        assert_eq!(crate::template::digest(&path), before.unwrap());
    }
}

#[test]
fn agent_cannot_drop_behavior_or_mutation_from_run_signals_after_test_first() {
    if signing_fixture::isolated(
        "signals::agent_cannot_drop_behavior_or_mutation_from_run_signals_after_test_first",
    ) {
        return;
    }
    let (r, id) = late_sensitive_build_fixture("signals-late-sensitive-drop");
    assert!(
        r.chain(&id)
            .iter()
            .any(|statement| statement["predicate"]["step"] == "test-first")
    );
    let original = r.saved(&id);
    let path = r
        .repo
        .join(format!(".git/adlc-next/runs/{id}/signals.json"));
    for drop in ["behavior-change", "mutation", "both"] {
        let mut edited = original.clone();
        if drop != "mutation" {
            edited["signals"]
                .as_array_mut()
                .unwrap()
                .retain(|signal| signal["id"] != "behavior-change");
        }
        if drop != "behavior-change" {
            edited["steps"]
                .as_array_mut()
                .unwrap()
                .retain(|step| step != "mutation");
        }
        std::fs::write(&path, edited.to_string()).unwrap();
        let refused = r.call(&["done"]);
        assert_eq!(
            refused["refusal"]["code"], "signals-state",
            "{drop}: {refused}"
        );
        assert!(
            refused["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("signals.json"),
            "{refused}"
        );
        assert!(!refused["refusal"]["next"].as_str().unwrap().is_empty());
    }
}

#[test]
fn agent_cannot_remove_signal_from_frozen_planning_ticket() {
    if signing_fixture::isolated("signals::agent_cannot_remove_signal_from_frozen_planning_ticket")
    {
        return;
    }
    let (r, id) = late_sensitive_build_fixture("signals-late-sensitive-ticket");
    let id_folder = adlc_evidence::run_folder::name(&id, None);
    assert_current_ticket_seal(&r, &id);
    let path = r
        .repo
        .join(format!(".adlc/changes/{id_folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let signals = ticket["signals"].as_array_mut().unwrap();
    assert!(
        signals
            .iter()
            .any(|signal| signal["id"] == "behavior-change")
    );
    signals.retain(|signal| signal["id"] != "behavior-change");
    std::fs::write(path, ticket.to_string()).unwrap();
    r.commit_all();
    assert_ticket_edit_refused(&r, &id);
}

#[test]
fn paired_signal_and_digest_edit_cannot_remove_chain_required_checks() {
    if signing_fixture::isolated(
        "signals::paired_signal_and_digest_edit_cannot_remove_chain_required_checks",
    ) {
        return;
    }
    let (r, id) = late_sensitive_build_fixture("signals-late-sensitive-paired");
    let dir = r.repo.join(format!(".git/adlc-next/runs/{id}"));
    let original_signals = r.saved(&id);
    let original_state: Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    let chain_before = r.chain(&id);
    assert!(
        chain_before
            .iter()
            .any(|statement| statement["predicate"]["step"] == "test-first")
    );
    for missing in ["mutation", "review"] {
        let mut signals = original_signals.clone();
        signals["signals"]
            .as_array_mut()
            .unwrap()
            .retain(|signal| signal["id"] != "behavior-change");
        signals["steps"]
            .as_array_mut()
            .unwrap()
            .retain(|step| step != missing);
        let bytes = signals.to_string();
        std::fs::write(dir.join("signals.json"), &bytes).unwrap();
        let mut state = original_state.clone();
        state["signals_sha256"] =
            json!(adlc_evidence::lower_hex(&Sha256::digest(bytes.as_bytes())));
        std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
        let refused = r.call(&["done"]);
        assert_eq!(
            refused["refusal"]["code"], "signals-state",
            "{missing}: {refused}"
        );
        assert!(
            refused["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(missing),
            "{refused}"
        );
        assert!(!refused["refusal"]["next"].as_str().unwrap().is_empty());
        assert_eq!(
            r.chain(&id),
            chain_before,
            "refusal must precede any new statement"
        );
    }
}

#[test]
fn config_refusal_after_signal_update_leaves_done_resumable() {
    if signing_fixture::isolated(
        "signals::config_refusal_after_signal_update_leaves_done_resumable",
    ) {
        return;
    }
    let r = Run::with_judge(
        "signals-config-rollback",
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"none","reason":"docs"},
            {"signal":"unclear-request","verdict":"add","reason":"needs planning"}
        ]}),
    );
    let started = r.call(&["start", "Clarify the documentation"]);
    let id = started["run"].as_str().unwrap();
    let id_folder = adlc_evidence::run_folder::name(id, None);
    assert_eq!(started["step"], "plan", "{started}");
    support::planning::write_plan(&r.repo, id);
    // A recorded planner answer keeps the planner dispatch, which reads the
    // model config. An open question would make the run wait for the owner,
    // and then the packet has no dispatch.
    std::fs::write(
        r.repo.join(format!(".adlc/changes/{id_folder}/questions.json")),
        json!([{"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Keeps rows portable."}]).to_string(),
    )
    .unwrap();
    let ticket_path = r
        .repo
        .join(format!(".adlc/changes/{id_folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&ticket_path).unwrap()).unwrap();
    ticket["decisions"] = json!([{
        "id":"D1","question":"Which format?","answer":"CSV","by":"owner",
        "specSection":null,"noChange":true
    }]);
    std::fs::write(&ticket_path, ticket.to_string()).unwrap();
    let repo = adlc_core::git::discover(&r.repo).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, id);
    let mut state = adlc_core::state::load(&repo.common_dir, id).unwrap();
    state.capabilities.insert("modelPerDispatch".into(), true);
    state.answers.push(adlc_core::state::Answer {
        question: "D1".into(),
        text: "CSV".into(),
        reply: None,
        by: adlc_core::state::AnswerBy::Owner,
        at: 1,
    });
    adlc_core::state::save_atomic(&dir, &state).unwrap();
    let before = std::fs::read(dir.join("signals.json")).unwrap();
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        json!({"models":{"roles":{"planner":{"model":17}}}}).to_string(),
    )
    .unwrap();
    let refused = r.call(&["done"]);
    assert_eq!(refused["refusal"]["code"], "config", "{refused}");
    assert_ne!(
        std::fs::read(dir.join("signals.json")).unwrap(),
        before,
        "after() must have saved a new signal record before the packet refusal"
    );
    let rolled_back = adlc_core::state::load(&repo.common_dir, id).unwrap();
    assert_eq!(rolled_back.open, state.open);
    assert_eq!(rolled_back.session, state.session);
    std::fs::write(r.repo.join(".adlc/config.json"), "{}").unwrap();
    let retry = r.call(&["done"]);
    assert_eq!(retry["ok"], true, "{retry}");
    assert_eq!(retry["step"], "questions", "{retry}");
}

#[test]
fn questions_without_a_question_only_asks_for_done() {
    if signing_fixture::isolated("signals::questions_without_a_question_only_asks_for_done") {
        return;
    }
    let r = Run::with_judge(
        "signals-no-questions",
        json!({"verdicts":[
            {"signal":"behavior-change","verdict":"none","reason":"docs"},
            {"signal":"unclear-request","verdict":"add","reason":"needs planning"}
        ]}),
    );
    let started = r.call(&["start", "Clarify the documentation"]);
    let id = started["run"].as_str().unwrap();
    support::planning::write_plan(&r.repo, id);
    let packet = r.call(&["done"]);
    assert_eq!(packet["step"], "questions", "{packet}");
    assert_eq!(packet["questions"], Value::Null, "{packet}");
    assert_eq!(packet["dispatch"], Value::Null, "{packet}");
    assert_eq!(
        packet["instruction"],
        "No planner question is open and no answer needs a link. Do not dispatch the planner. Call done: the core passes this step, or it returns a new question to relay.",
        "{packet}"
    );
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["step"], "plan-approval", "{done}");
}

#[test]
fn signal_write_interrupted_before_rename_accepts_previous_digest() {
    if signing_fixture::isolated(
        "signals::signal_write_interrupted_before_rename_accepts_previous_digest",
    ) {
        return;
    }
    let r = Run::new("signals-interrupted-rename");
    let started = r.call(&["start", "Edit README.md"]);
    let id = started["run"].as_str().unwrap();
    let dir = r.repo.join(format!(".git/adlc-next/runs/{id}"));
    let old_bytes = std::fs::read(dir.join("signals.json")).unwrap();
    let mut pending = r.saved(id);
    pending["size"] = json!("full");
    let mut state: Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    state["previous_signals_sha256"] = json!(adlc_evidence::lower_hex(&Sha256::digest(&old_bytes)));
    state["signals_sha256"] = json!(format!(
        "{}",
        adlc_evidence::lower_hex(&Sha256::digest(pending.to_string().as_bytes()))
    ));
    std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
    std::fs::write(r.repo.join("README.md"), "Synthetic docs change\n").unwrap();
    r.commit_all();
    let resumed = r.call(&["done"]);
    assert_eq!(resumed["ok"], true, "{resumed}");
    assert!(resumed["step"].is_null(), "{resumed}");
}

/// Replaces the run id, folder, scratch folder, hex digests and times, which differ between runs.
fn normalized(value: &Value, run: &str, repo: &str) -> Value {
    let folder = adlc_evidence::run_folder::name(run, None);
    let slashed_repo = repo.replace('\\', "/");
    match value {
        Value::String(text) => {
            let text = text
                .replace(repo, "<repo>")
                .replace(&slashed_repo, "<repo>")
                .replace(run, "<run>")
                .replace(&folder, "<folder>");
            let digest = text.strip_prefix("sha256:").unwrap_or(&text);
            let hex = digest.len() >= 7 && digest.bytes().all(|b| b.is_ascii_hexdigit());
            let time = text.len() >= 20
                && text.as_bytes()[4] == b'-'
                && text.as_bytes()[10] == b'T'
                && text[..4].bytes().all(|b| b.is_ascii_digit());
            json!(if hex {
                "<hex>".into()
            } else if time {
                "<time>".into()
            } else {
                text
            })
        }
        Value::Array(items) => items
            .iter()
            .map(|item| normalized(item, run, repo))
            .collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| {
                // Durations, such as `wallMs` in the status packet, differ on each run.
                let value = if key.ends_with("Ms") && value.is_number() {
                    json!("<ms>")
                } else {
                    normalized(value, run, repo)
                };
                (key.replace(run, "<run>"), value)
            })
            .collect(),
        other => other.clone(),
    }
}

/// Runs a change that edits adlc-next's config and policy file. Returns the normalized
/// packets, saved signals and statement predicates.
fn policy_edit_run(label: &str, config: Value) -> (Value, Vec<Value>) {
    let r = Run::new(label);
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::create_dir_all(r.repo.join("policy")).unwrap();
    std::fs::write(r.repo.join(".adlc/config.json"), config.to_string()).unwrap();
    std::fs::write(r.repo.join("policy/org.json"), "{}\n").unwrap();
    r.commit_all();
    let started = r.call(&["start", "Edit policy/org.json"]);
    assert_eq!(started["ok"], true, "{started}");
    let id = started["run"].as_str().unwrap().to_owned();
    std::fs::write(
        r.repo.join("policy/org.json"),
        "{\"gate\":{\"mode\":\"warn\"}}\n",
    )
    .unwrap();
    let packets = r.finish_with_packets(started);
    let chain = r.chain(&id);
    let statements: Vec<Value> = chain.iter().map(|s| s["predicate"].clone()).collect();
    let all = json!({"packets": packets, "signals": r.saved(&id), "statements": statements});
    let repo = r.repo.to_string_lossy().into_owned();
    (normalized(&all, &id, &repo), statements)
}

#[test]
fn no_section_keeps_packets_and_statements() {
    if signing_fixture::isolated("signals::no_section_keeps_packets_and_statements") {
        return;
    }
    // Without humanGates, a change to the policy file raises no new signal and no new trust root.
    let config = json!({"test": {"command": "git status --short"}, "policy": "policy/org.json"});
    let (actual, _) = policy_edit_run("human-gates-no-section", config);
    let actual = serde_json::to_string_pretty(&actual).unwrap();
    let golden = include_str!("../fixtures/human_gates_no_section.json");
    assert!(
        actual.trim_end() == golden.trim_end(),
        "packets or statements changed without humanGates:\n{actual}"
    );
}

#[test]
fn a_section_raises_gate_policy_change_and_the_approval_records_it() {
    if signing_fixture::isolated(
        "signals::a_section_raises_gate_policy_change_and_the_approval_records_it",
    ) {
        return;
    }
    let config = json!({
        "test": {"command": "git status --short"},
        "policy": "policy/org.json",
        "humanGates": {"level": "strict"}
    });
    let (actual, statements) = policy_edit_run("human-gates-section", config);
    let signals = actual["signals"]["signals"].as_array().unwrap();
    for id in ["gate-policy-change", "trust-root-change"] {
        assert!(signals.iter().any(|s| s["id"] == id), "{id}: {actual}");
    }
    let approvals: Vec<&Value> = statements
        .iter()
        .filter(|s| s["step"] == "plan-approval")
        .collect();
    assert_eq!(
        approvals.len(),
        1,
        "strict mode must ask for one plan approval when the plan did not change: {actual}"
    );
    let approval = approvals[0];
    assert!(
        approval["signals"]
            .as_array()
            .unwrap()
            .contains(&json!("gate-policy-change")),
        "{approval}"
    );
}

#[test]
fn start_refuses_an_unknown_rule_pack() {
    if signing_fixture::isolated("signals::start_refuses_an_unknown_rule_pack") {
        return;
    }
    let r = Run::new("signals-unknown-rule-pack");
    std::fs::create_dir_all(r.repo.join(".adlc")).unwrap();
    std::fs::write(
        r.repo.join(".adlc/config.json"),
        json!({"packs":{"use":["accessibility","rust-lint","typescript-lint","synthetic"]}})
            .to_string(),
    )
    .unwrap();
    r.commit_all();
    let refused = r.call(&["start", "Edit README.md"]);
    assert_eq!(refused["refusal"]["code"], "config", "{refused}");
    assert!(
        refused["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown pack `synthetic`"),
        "{refused}"
    );
}

fn ticket_at(r: &Run, id: &str) -> (PathBuf, Value) {
    let id_folder = adlc_evidence::run_folder::name(id, None);
    let path = r
        .repo
        .join(format!(".adlc/changes/{id_folder}/ticket.json"));
    let ticket = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    (path, ticket)
}

fn ids(value: &Value) -> Vec<&str> {
    value["signals"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["id"].as_str())
        .collect()
}

/// A run with no judge, its plan written and `retractions` set in the ticket.
fn retracting(label: &str, request: &str, retractions: Value) -> (Run, String, Value) {
    let mut r = Run::new(label);
    r.key.clear();
    // The built-in table has every step, so start records no not-run statement with the signals.
    r.table = "builtin";
    r.configure_test_command();
    let started = r.call(&["start", request]);
    assert_eq!(started["ok"], true, "{started}");
    let id = started["run"].as_str().unwrap().to_string();
    support::planning::write_plan(&r.repo, &id);
    let (path, mut ticket) = ticket_at(&r, &id);
    ticket["retractions"] = retractions;
    std::fs::write(&path, ticket.to_string()).unwrap();
    let done = r.call(&["done"]);
    (r, id, done)
}

#[test]
fn no_judge_records_judge_unavailable_once() {
    if signing_fixture::isolated("signals::no_judge_records_judge_unavailable_once") {
        return;
    }
    let mut r = Run::new("signals-judge-unavailable");
    r.key.clear();
    let started = r.call(&["start", "Improve the export"]);
    let id = started["run"].as_str().unwrap().to_string();
    let saved = r.saved(&id);
    assert_eq!(saved["judge"], "unavailable", "{saved}");
    assert!(saved.get("startJudge").is_none(), "{saved}");
    // Without a judge, behavior-change stays the conservative default.
    let behavior = saved["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "behavior-change")
        .expect("behavior-change is added");
    assert!(behavior["reason"].as_str().unwrap().contains("unavailable"));
    support::planning::write_plan(&r.repo, &id);
    let (path, mut ticket) = ticket_at(&r, &id);
    ticket["judge"] = json!("unavailable");
    std::fs::write(&path, ticket.to_string()).unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    let (_, ticket) = ticket_at(&r, &id);
    assert_eq!(ticket["judge"], "unavailable", "{ticket}");
    assert_eq!(ticket.to_string().matches("\"judge\":").count(), 1);
    assert!(r.stub.requests().is_empty());
}

#[test]
fn start_says_when_the_judge_is_unavailable() {
    if signing_fixture::isolated("signals::start_says_when_the_judge_is_unavailable") {
        return;
    }
    let mut r = Run::new("signals-judge-unavailable-notice");
    r.key.clear();
    r.table = "builtin";
    r.configure_test_command();
    let started = r.call(&["start", "Improve the export"]);
    assert_eq!(started["ok"], true, "{started}");
    let id = started["run"].as_str().unwrap().to_string();
    let saved = r.saved(&id);
    let notice = started["notice"].as_str().expect("start has a notice");
    assert!(notice.contains("No signal judge is available"), "{notice}");
    // The notice names each signal that start added without a judgment, and nothing else.
    let unjudged: Vec<&str> = saved["signals"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| {
            s["reason"]
                .as_str()
                .unwrap()
                .starts_with("judge not configured")
        })
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert!(unjudged.contains(&"behavior-change"), "{saved}");
    assert!(
        notice.contains(&format!(
            "So start added {} without a judgment",
            unjudged.join(", ")
        )),
        "{notice}"
    );
    assert!(
        notice.contains("the run takes the steps that they switch on"),
        "{notice}"
    );
    for fix in ["judgeDispatch", "OpenCode plugin", "adlc_next MCP tool"] {
        assert!(notice.contains(fix), "{fix}: {notice}");
    }
    // The notice changes nothing: the fail-closed lane stays.
    assert_eq!(saved["judge"], "unavailable", "{saved}");
    assert!(
        saved["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "premortem"),
        "{saved}"
    );
}

#[test]
fn a_judge_that_answers_records_no_unavailable_judge() {
    if signing_fixture::isolated("signals::a_judge_that_answers_records_no_unavailable_judge") {
        return;
    }
    let mut r = Run::with_judge(
        "signals-judge-answered",
        json!({"verdicts": [
            {"signal": "behavior-change", "verdict": "add", "reason": "changes the export"},
            {"signal": "unclear-request", "verdict": "none", "reason": "clear"}
        ]}),
    );
    r.table = "builtin";
    r.configure_test_command();
    let started = r.call(&["start", "Improve the export"]);
    let id = started["run"].as_str().unwrap().to_string();
    assert!(r.saved(&id).get("judge").is_none());
    assert!(
        !started["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("No signal judge is available"),
        "{started}"
    );
    support::planning::write_plan(&r.repo, &id);
    // A planner cannot claim a missing judge in the ticket.
    let (path, mut ticket) = ticket_at(&r, &id);
    ticket["judge"] = json!("unavailable");
    std::fs::write(&path, ticket.to_string()).unwrap();
    let done = r.call(&["done"]);
    assert_eq!(done["ok"], true, "{done}");
    assert!(ticket_at(&r, &id).1.get("judge").is_none());

    for (label, lines, expected) in [
        ("bounded-stays", 50, "light"),
        ("bounded-grows", 51, "full"),
    ] {
        let mut r = Run::with_judge(
            label,
            json!({"verdicts":[
                {"signal":"behavior-change","verdict":"add","reason":"changes rows"},
                {"signal":"unclear-request","verdict":"none","reason":"clear"}
            ]}),
        );
        r.table = "builtin";
        r.configure_test_command();
        std::fs::create_dir_all(r.repo.join("src")).unwrap();
        std::fs::write(r.repo.join("src/export.js"), "").unwrap();
        r.commit_all();
        let started = r.call(&["start", "Improve the export"]);
        let id = started["run"].as_str().unwrap().to_string();
        assert_eq!(r.saved(&id)["size"], "light", "{label}: {started}");
        assert_eq!(r.saved(&id)["startLevel"], "light", "{label}: {started}");
        assert!(
            r.saved(&id).get("levelChanges").is_none(),
            "{label}: {}",
            r.saved(&id)
        );
        support::planning::write_plan(&r.repo, &id);
        let folder = support::planning::folder(&r.repo, &id);
        std::fs::write(
            r.repo.join(format!(".adlc/changes/{folder}/spec.md")),
            support::planning::SPEC
                .replace("cargo test", "git --version")
                .replace(
                    "EMPTY_INPUT=1 git --version",
                    "git rev-parse --show-toplevel",
                ),
        )
        .unwrap();
        let (path, mut ticket) = ticket_at(&r, &id);
        ticket["scope"] = json!(["src/export.js"]);
        std::fs::write(path, ticket.to_string()).unwrap();
        let build = r.call(&["done"]);
        assert_eq!(build["step"], "build", "{label}: {build}");
        let ticket = ticket_at(&r, &id).1;
        assert_eq!(ticket["size"], "light", "{label}: {ticket}");
        assert_eq!(
            ticket["tests"],
            json!({"required":false,"skipReason":"light change"})
        );
        let state_dir = r.repo.join(format!(".git/adlc-next/runs/{id}"));
        assert!(state_dir.join("ticket-lock.json").is_file(), "{label}");
        std::fs::write(
            r.repo.join("src/export.js"),
            (0..lines)
                .map(|i| format!("export const row{i} = {i};\n"))
                .collect::<String>(),
        )
        .unwrap();
        r.commit_all();
        let mut packet = r.call(&["done"]);
        if packet["step"] == "premortem" {
            packet = r.call(&["done"]);
        }
        assert_eq!(r.saved(&id)["size"], expected, "{label}: {packet}");
        let saved = r.saved(&id);
        let level = &saved["levelChanges"];
        let state: Value =
            serde_json::from_slice(&std::fs::read(state_dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(state["level"]["start"], "light", "{label}: {state}");
        assert_eq!(state["level"]["final"], expected, "{label}: {state}");
        if lines == 51 {
            assert_eq!(level.as_array().unwrap().len(), 1, "{label}: {level}");
            assert_eq!(level[0]["from"], "light", "{label}: {level}");
            assert_eq!(level[0]["to"], "full", "{label}: {level}");
            assert_eq!(level[0]["at"], "build", "{label}: {level}");
            assert_eq!(level[0]["origin"], "light line limit", "{label}: {level}");
            assert_eq!(level[0]["lines"], 51, "{label}: {level}");
            assert_eq!(level[0]["lightLines"], 50, "{label}: {level}");
            let shown = level.to_string();
            assert!(
                !shown.contains("Improve") && !shown.contains("export"),
                "{label}: {shown}"
            );
            assert_eq!(packet["step"], "plan-approval", "{label}: {packet}");
            support::signing::approve_signal_plan(&r.repo, &id);
            packet = r.call(&["done"]);
            if packet["step"] == "premortem" {
                packet = r.call(&["done"]);
            }
            assert_eq!(packet["step"], "test-first", "{label}: {packet}");
            std::fs::create_dir_all(r.repo.join("tests")).unwrap();
            std::fs::write(r.repo.join("tests/export.rs"), "#[test]\nfn rows() {}\n").unwrap();
            r.commit_all();
            let refused = r.call(&["done"]);
            assert_eq!(refused["ok"], false, "{label}: {refused}");
            assert!(
                state_dir.join("output/test-first/run-b.log").is_file(),
                "{label}: {refused}"
            );
            assert!(
                r.chain(&id)
                    .iter()
                    .all(|s| s["predicate"]["step"] != "test-first")
            );
        } else {
            assert!(level.is_null(), "{label}: {level}");
            assert_eq!(packet["step"], "static-checks", "{label}: {packet}");
        }
    }
}

#[test]
fn the_planner_retracts_judgment_signals_with_a_reason() {
    if signing_fixture::isolated("signals::the_planner_retracts_judgment_signals_with_a_reason") {
        return;
    }
    let (r, id, done) = retracting(
        "signals-retract",
        "Improve the list",
        json!([
            {"id": "unclear-request", "reason": "The spec names one outcome."},
            {"id": "outside-dependency", "reason": "The change reads only local files."}
        ]),
    );
    assert_eq!(done["ok"], true, "{done}");
    // Plan approval still covers the retractions, and shows them to the owner.
    assert_eq!(done["step"], "plan-approval", "{done}");
    assert!(done.to_string().contains("Retracted signals"), "{done}");
    let saved = r.saved(&id);
    assert_eq!(ids(&saved), ["behavior-change"], "{saved}");
    let retracted = saved["retracted"].as_array().unwrap();
    assert_eq!(retracted.len(), 2, "{saved}");
    assert_eq!(retracted[0]["id"], "unclear-request");
    assert_eq!(retracted[0]["reason"], "The spec names one outcome.");
    assert!(
        retracted[0]["was"]
            .as_str()
            .unwrap()
            .contains("judge not configured")
    );
    let steps = saved["steps"].as_array().unwrap();
    assert!(!steps.contains(&json!("questions")), "{saved}");
    assert!(steps.contains(&json!("plan-approval")), "{saved}");
    // The ticket keeps the reasons, so the review packet carries them.
    let (_, ticket) = ticket_at(&r, &id);
    assert_eq!(ids(&ticket), ["behavior-change"], "{ticket}");
    assert_eq!(ticket["retractions"].as_array().unwrap().len(), 2);
    assert_eq!(ticket["judge"], "unavailable");
    // The approval covers the retractions; later refreshes keep the signals out.
    r.call(&[
        "answer",
        done["questions"][0]["id"].as_str().unwrap(),
        "approve",
    ]);
    let approved = r.call(&["done"]);
    assert_eq!(approved["ok"], true, "{approved}");
    assert_ne!(approved["step"], "plan-approval", "{approved}");
    assert_eq!(ids(&r.saved(&id)), ["behavior-change"]);
    let approval = r
        .chain(&id)
        .into_iter()
        .find(|s| s["predicate"]["step"] == "plan-approval")
        .expect("a plan-approval statement");
    assert_eq!(approval["predicate"]["result"], "pass", "{approval}");
    assert_eq!(
        approval["predicate"]["signals"],
        json!(["behavior-change"]),
        "{approval}"
    );
}

/// Section 5, "Retracting a judgment signal", and section 6, "`test-first` after `build`". The
/// planner retracts a judged `behavior-change`, so the run builds without a failing test. The
/// build's diff decides what comes next: a test for code that exists needs no failing test, and
/// production code gets a late `test-first` that proves the test on the run's starting tree. A
/// build that changes only dependency versions gets no `test-first`, and the gate asks for no
/// changed test.
#[test]
fn a_retracted_behavior_change_comes_back_from_the_diff_without_a_vacuous_test() {
    if signing_fixture::isolated(
        "signals::a_retracted_behavior_change_comes_back_from_the_diff_without_a_vacuous_test",
    ) {
        return;
    }
    /// What the build's diff asks for after the build.
    #[derive(Clone, Copy, PartialEq)]
    enum After {
        /// Production code: a late `test-first` with a failing test.
        FailingTest,
        /// Tests only: a late `test-first` that needs no failing test.
        NoFailingTest,
        /// Tests only, then production code before `test-first`.
        LateCode,
        /// Dependency versions only: no `test-first`, and the gate asks for no changed test.
        NoTestFirst,
    }
    // A plain new test raises no behavior-change, so the test-only builds ignore a test, which
    // does. `base` is committed before the run starts; `commit` is the build's commit.
    let test: &[(&str, &str)] = &[(
        "tests/export.rs",
        "#[test]\n#[ignore]\nfn rows_export() {}\n",
    )];
    let workspace = |version: &str| format!("overrides:\n  esbuild: {version}\n");
    let lock = |version: &str| {
        format!(
            "lockfileVersion: '9.0'\n\noverrides:\n  esbuild: {version}\n\npackages:\n\n  esbuild@{version}: {{}}\n"
        )
    };
    let (old_workspace, old_lock) = (workspace("0.24.2"), lock("0.24.2"));
    let (new_workspace, new_lock) = (workspace("0.25.0"), lock("0.25.0"));
    // The gate verifies signed statements against the base's signing domain.
    let pinned: &[(&str, &str)] = &[
        (
            ".adlc/config.json",
            r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"command":"git status --short"}}"#,
        ),
        ("pnpm-workspace.yaml", &old_workspace),
        ("pnpm-lock.yaml", &old_lock),
    ];
    let pin: &[(&str, &str)] = &[
        ("pnpm-workspace.yaml", &new_workspace),
        ("pnpm-lock.yaml", &new_lock),
    ];
    for (label, base, commit, after) in [
        (
            "signals-retract-behavior-test-only",
            &[][..],
            test,
            After::NoFailingTest,
        ),
        (
            "signals-retract-behavior-late-code",
            &[][..],
            test,
            After::LateCode,
        ),
        (
            "signals-retract-behavior-code",
            &[][..],
            &[("src/export.js", "export const rows = 1;\n")][..],
            After::FailingTest,
        ),
        (
            "signals-retract-behavior-dependency-pin",
            pinned,
            pin,
            After::NoTestFirst,
        ),
    ] {
        // The rows with no base files copy one run at `build`: they differ only in the build's
        // commit. The test binary builds that run once, into a template.
        let at_build = || {
            let mut r = Run::new(label);
            r.key.clear();
            r.table = "builtin";
            r.configure_test_command();
            for (path, body) in base {
                std::fs::write(r.repo.join(path), body).unwrap();
            }
            r.commit_all();
            let start = signing_fixture::git(&r.repo, &["rev-parse", "HEAD"]);
            let start = start.trim();
            if after == After::NoTestFirst {
                // A local ref of origin's default branch: the statements bind the change to it, as
                // the gate checks them.
                signing_fixture::git(
                    &r.repo,
                    &["update-ref", "refs/remotes/origin/master", start],
                );
            }
            let started = r.call(&["start", "Improve the list"]);
            let id = started["run"].as_str().unwrap().to_string();
            let id_folder = adlc_evidence::run_folder::name(&id, None);
            support::planning::write_plan(&r.repo, &id);
            std::fs::write(
                r.repo.join(format!(".adlc/changes/{id_folder}/spec.md")),
                support::planning::SPEC.replace("cargo test", "git --version"),
            )
            .unwrap();
            let (ticket_path, mut ticket) = ticket_at(&r, &id);
            ticket["signals"] = json!([]);
            ticket["retractions"] = json!([
                {"id": "behavior-change", "reason": "Only tests for code that exists change."},
                {"id": "unclear-request", "reason": "The spec names one outcome."},
                {"id": "outside-dependency", "reason": "The change reads only local files."}
            ]);
            std::fs::write(&ticket_path, ticket.to_string()).unwrap();
            let approval = r.call(&["done"]);
            assert_eq!(approval["step"], "plan-approval", "{label}: {approval}");
            assert!(
                approval.to_string().contains("Retracted signals"),
                "{label}"
            );
            let saved = r.saved(&id);
            assert!(ids(&saved).is_empty(), "{label}: {saved}");
            for step in ["premortem", "test-first", "mutation"] {
                assert!(
                    !saved["steps"].as_array().unwrap().contains(&json!(step)),
                    "{label}: {saved}"
                );
            }
            assert_eq!(ticket_at(&r, &id).1["tests"]["required"], false, "{label}");
            r.call(&[
                "answer",
                approval["questions"][0]["id"].as_str().unwrap(),
                "approve",
            ]);
            let build = r.call(&["done"]);
            assert_eq!(build["step"], "build", "{label}: {build}");
            (r, json!({"id": id, "start": start}))
        };
        let (r, note) = if base.is_empty() {
            Run::prepared("retract-at-build", label, "builtin", vec![], at_build)
        } else {
            at_build()
        };
        let id = note["id"].as_str().unwrap().to_owned();
        let start = note["start"].as_str().unwrap();
        for (path, body) in commit {
            let file = r.repo.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, body).unwrap();
        }
        r.commit_all();
        let packet = r.done_past_premortem();
        if after == After::NoTestFirst {
            // The diff raises dependency-change, not behavior-change: no test-first comes back.
            assert_ne!(packet["step"], "test-first", "{label}: {packet}");
            let saved = r.saved(&id);
            assert_eq!(ids(&saved), ["dependency-change"], "{label}: {saved}");
            let steps = saved["steps"].as_array().unwrap();
            assert!(steps.contains(&json!("advisory-check")), "{label}: {saved}");
            assert!(!steps.contains(&json!("test-first")), "{label}: {saved}");
            // Static checks, advisory-check and review close the run. A stand-in for each
            // reviewer subagent answers with no finding.
            let mut packet = packet;
            for _ in 0..20 {
                if packet["step"].is_null() {
                    break;
                }
                assert_eq!(packet["ok"], true, "{label}: {packet}");
                for _ in packet["mayWrite"].as_array().into_iter().flatten() {
                    r.stub.push(Response::json(
                        200,
                        json!({
                            "model": "synthetic/reviewer",
                            "choices": [{"message": {"content": json!({"findings": []}).to_string()}}],
                            "usage": {"prompt_tokens": 1, "completion_tokens": 1}
                        }),
                    ));
                }
                support::review_harness::answer(&r.repo, &packet, &r.stub.url());
                packet = r.call(&["done"]);
            }
            assert!(packet["step"].is_null(), "{label}: {packet}");
            let chain = r.chain(&id);
            assert!(
                chain.iter().all(|s| s["predicate"]["step"] != "test-first"),
                "{label}"
            );
            assert_eq!(
                chain.last().unwrap()["predicate"]["step"],
                "certificate",
                "{label}"
            );
            // The gate accepts the run with no changed test.
            let server = gate_server::Server::new();
            let output = support::command()
                .current_dir(&r.repo)
                .env("GITHUB_API_URL", &server.url)
                .env("GITHUB_TOKEN", ["synthetic", "gate", "value"].join("-"))
                .env_remove("GH_TOKEN")
                .env_remove("ADLC_NEXT_BIN")
                .args([
                    "verify",
                    "--base",
                    start,
                    "--head",
                    "HEAD",
                    "--pr",
                    "7",
                    "--repo",
                    "example/project",
                    "--remote",
                    "offline",
                    "--mode",
                    "enforce",
                ])
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success(),
                "{label}: {report}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(!report.contains("No changed test"), "{label}: {report}");
            continue;
        }
        // The diff raises behavior-change by rule: test-first comes after the build.
        assert_eq!(packet["step"], "test-first", "{label}: {packet}");
        let steps = r.saved(&id)["steps"].clone();
        let steps: Vec<&str> = steps
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect();
        let first_build = steps.iter().position(|s| *s == "build").unwrap();
        let test_first = steps.iter().position(|s| *s == "test-first").unwrap();
        assert!(first_build < test_first, "{label}: {steps:?}");
        let instruction = packet["instruction"].as_str().unwrap();
        let state_dir = r.repo.join(format!(".git/adlc-next/runs/{id}"));
        if after == After::FailingTest {
            // Production code changed: the test must fail on the starting tree.
            assert!(
                instruction.starts_with("The new test must fail on the run's starting tree."),
                "{label}: {instruction}"
            );
            std::fs::create_dir_all(r.repo.join("tests")).unwrap();
            std::fs::write(r.repo.join("tests/export.rs"), "#[test]\nfn rows() {}\n").unwrap();
            r.commit_all();
            let refused = r.call(&["done"]);
            assert_eq!(refused["ok"], false, "{label}: {refused}");
            assert!(
                state_dir.join("output/test-first/run-b.log").is_file(),
                "{label}: the proof runs the test on the starting tree: {refused}"
            );
            assert!(
                r.chain(&id)
                    .iter()
                    .all(|s| s["predicate"]["step"] != "test-first"),
                "{label}"
            );
        } else {
            assert!(
                instruction.starts_with(
                    "The build changed no production code, so no failing test is needed."
                ),
                "{label}: {instruction}"
            );
            let write_code = || {
                std::fs::create_dir_all(r.repo.join("src")).unwrap();
                std::fs::write(r.repo.join("src/export.js"), "export const rows = 1;\n").unwrap();
                r.commit_all();
            };
            if after == After::LateCode {
                // Only tests may follow the build's commit: no pass without proof.
                write_code();
                let refused = r.call(&["done"]);
                assert_eq!(refused["ok"], false, "{label}: {refused}");
                assert!(
                    r.chain(&id)
                        .iter()
                        .all(|s| s["predicate"]["step"] != "test-first"),
                    "{label}"
                );
                continue;
            }
            let passed = r.call(&["done"]);
            assert_eq!(passed["ok"], true, "{label}: {passed}");
            assert_eq!(passed["step"], "build", "{label}: {passed}");
            let chain = r.chain(&id);
            let statement = chain
                .iter()
                .find(|s| s["predicate"]["step"] == "test-first")
                .expect("a test-first statement");
            assert_eq!(statement["predicate"]["result"], "pass", "{label}");
            assert!(
                statement["predicate"]["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["name"] == "no-test-proof"),
                "{label}: {statement}"
            );
            assert!(!state_dir.join("output/test-first/run-b.log").exists());
            // The pass holds only while no production code changes.
            write_code();
            let refused = r.call(&["done"]);
            assert_eq!(refused["ok"], false, "{label}: {refused}");
            assert!(
                refused["refusal"]["message"].as_str().unwrap().starts_with(
                    "Production code changed after test-first passed without a failing test"
                ),
                "{label}: {refused}"
            );
        }
    }
}

/// Section 6, "No new test". A person approves `- No new test:` for a change that keeps
/// behavior, such as a refactor. `test-first` then asks for no failing test, the build may change
/// production code, and mutation still checks the changed lines.
#[test]
fn an_approved_no_new_test_reason_needs_no_failing_test_and_keeps_mutation() {
    if signing_fixture::isolated(
        "signals::an_approved_no_new_test_reason_needs_no_failing_test_and_keeps_mutation",
    ) {
        return;
    }
    let mut r = Run::new("signals-approved-no-new-test");
    r.key.clear();
    r.table = "builtin";
    r.configure_test_command();
    let started = r.call(&["start", "Improve the list"]);
    let id = started["run"].as_str().unwrap().to_string();
    let id_folder = adlc_evidence::run_folder::name(&id, None);
    support::planning::write_plan(&r.repo, &id);
    std::fs::write(
        r.repo.join(format!(".adlc/changes/{id_folder}/spec.md")),
        support::planning::SPEC
            .replace("cargo test", "git --version")
            .replace(
                "- Rows export as plain text.\n",
                "- Rows export as plain text.\n- No new test: The change renames a private helper and keeps every behavior.\n",
            ),
    )
    .unwrap();
    let (ticket_path, mut ticket) = ticket_at(&r, &id);
    ticket["signals"] = json!([]);
    ticket["retractions"] = json!([
        {"id": "unclear-request", "reason": "The spec names one outcome."},
        {"id": "outside-dependency", "reason": "The change reads only local files."}
    ]);
    std::fs::write(&ticket_path, ticket.to_string()).unwrap();
    let approval = r.call(&["done"]);
    assert_eq!(approval["step"], "plan-approval", "{approval}");
    r.call(&[
        "answer",
        approval["questions"][0]["id"].as_str().unwrap(),
        "approve",
    ]);
    let packet = r.done_past_premortem();
    assert_eq!(packet["step"], "test-first", "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .starts_with("The approved plan says that no new test is needed."),
        "{packet}"
    );
    let build = r.call(&["done"]);
    assert_eq!(build["step"], "build", "{build}");
    let chain = r.chain(&id);
    let statement = chain
        .iter()
        .find(|s| s["predicate"]["step"] == "test-first")
        .expect("a test-first statement");
    assert!(
        statement["predicate"]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "no-test-proof"),
        "{statement}"
    );
    assert!(
        r.saved(&id)["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("mutation"))
    );
    // Production code may change at build: the approval covers it.
    std::fs::create_dir_all(r.repo.join("src")).unwrap();
    std::fs::write(r.repo.join("src/export.js"), "export const rows = 1;\n").unwrap();
    r.commit_all();
    let checked = r.call(&["done"]);
    assert_eq!(checked["ok"], true, "{checked}");
    assert_ne!(checked["step"], "build", "{checked}");
}

#[test]
fn the_planner_cannot_retract_a_rule_signal() {
    if signing_fixture::isolated("signals::the_planner_cannot_retract_a_rule_signal") {
        return;
    }
    let mut r = Run::new("signals-retract-rule");
    r.key.clear();
    r.table = "builtin";
    r.configure_test_command();
    let started = r.call(&["start", "Cache the export"]);
    let id = started["run"].as_str().unwrap().to_string();
    let before = ids(&r.saved(&id))
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    support::planning::write_plan(&r.repo, &id);
    let (path, mut ticket) = ticket_at(&r, &id);
    ticket["retractions"] = json!([{"id": "outside-dependency", "reason": "Local only."}]);
    std::fs::write(&path, ticket.to_string()).unwrap();
    let done = r.call(&["done"]);
    // The core refuses a rule-raised signal.
    assert_eq!(done["ok"], false, "{done}");
    assert_eq!(done["refusal"]["code"], "retraction", "{done}");
    assert!(
        done["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("raised by a rule"),
        "{done}"
    );
    let saved = r.saved(&id);
    assert_eq!(ids(&saved), before, "{saved}");
    assert!(saved.get("retracted").is_none(), "{saved}");
}

#[test]
fn open_questions_raise_owner_decision() {
    if signing_fixture::isolated("signals::open_questions_raise_owner_decision") {
        return;
    }
    let mut r = Run::new("signals-retract-questions");
    r.key.clear();
    r.table = "builtin";
    r.configure_test_command();
    let started = r.call(&["start", "Improve the export"]);
    let id = started["run"].as_str().unwrap().to_string();
    let id_folder = adlc_evidence::run_folder::name(&id, None);
    support::planning::write_plan(&r.repo, &id);
    let dir = r.repo.join(format!(".adlc/changes/{id_folder}"));
    std::fs::write(
        dir.join("questions.json"),
        json!([{"id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],"recommended":"CSV","reason":"Keeps rows portable."}]).to_string(),
    )
    .unwrap();
    let (path, mut ticket) = ticket_at(&r, &id);
    ticket["retractions"] = json!([{"id": "unclear-request", "reason": "Clear."}]);
    std::fs::write(&path, ticket.to_string()).unwrap();
    let done = r.call(&["done"]);
    assert!(done.get("refusal").is_none(), "{done}");
    let saved = r.saved(&id);
    assert!(ids(&saved).contains(&"owner-decision"), "{saved}");
    assert!(!ids(&saved).contains(&"unclear-request"), "{saved}");
}
