mod support;

use adlc_core::{approve, engine::Engine, git, planning, steps};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const CONFIG: &str = ".adlc/config.json";
const SESSION: &str = "test-command-fixture";

struct Run {
    top: PathBuf,
    engine: Engine,
    id: String,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}

impl Run {
    fn new(table: steps::StepTable, test: Option<Value>) -> Self {
        Self::with_engine(test, |top| Engine::new(top.into(), table))
    }

    fn with_engine(test: Option<Value>, engine: impl FnOnce(&Path) -> Engine) -> Self {
        Self::with_config(test, true, engine)
    }

    fn with_config(
        test: Option<Value>,
        has_config: bool,
        engine: impl FnOnce(&Path) -> Engine,
    ) -> Self {
        let scratch = support::scratch_repo("test-command");
        let top = scratch.path.clone();
        fs::create_dir(top.join(".adlc")).unwrap();
        let mut config = json!({"signing":{"mode":"unsigned"},"unrelated":{"keep":true}});
        if let Some(test) = test {
            config["test"] = test;
        }
        if has_config {
            fs::write(top.join(CONFIG), config.to_string()).unwrap();
        }
        fs::write(
            top.join("package.json"),
            r#"{"scripts":{"test":"node --test"}}"#,
        )
        .unwrap();
        let engine = engine(&top);
        let mut run = Self {
            top,
            engine,
            id: String::new(),
            _scratch: scratch,
        };
        run.commit(".");
        let start = run.ask("start", json!({"request":"Export rows as readable text","capabilities":{"approvalPrompt":true}}));
        run.id = start["run"]
            .as_str()
            .unwrap_or_else(|| panic!("{start}"))
            .into();
        support::planning::write_plan(&run.top, &run.id);
        run.commit(&format!(".adlc/changes/{}", run.id));
        run
    }

    fn ask(&self, op: &str, mut args: Value) -> Value {
        args["session"] = json!(SESSION);
        args["op"] = json!(op);
        support::handle(&self.engine, &args)
    }

    fn forwarded_next(&self) -> Value {
        support::serve(&self.engine, &json!({"session":SESSION,"op":"next"}))
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.top)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim_end().into()
    }

    fn commit(&self, path: &str) {
        self.git(&["add", "--", path]);
        self.git(&["commit", "-m", "Synthetic fixture", "--", path]);
    }

    fn done(&self) -> Value {
        let reply = self.ask("done", json!({}));
        if support::planning::commit_after_refusal(&self.top, &reply) {
            return self.ask("done", json!({}));
        }
        reply
    }

    fn answer(&self, question: &str, text: &str) -> Value {
        self.ask("answer", json!({"question":question,"text":text}))
    }

    fn guard(&self, tool: &str, args: Value) -> Value {
        self.ask("tool-before", json!({"tool":tool,"args":args}))
    }

    fn guarded_commit(&self, path: &str) {
        for command in [
            format!("git add -- {path}"),
            format!("git commit -m \"Synthetic fixture\" -- {path}"),
        ] {
            let reply = self.guard("bash", json!({"command":command}));
            assert_eq!(reply["decision"], "allow", "{reply}");
        }
        self.commit(path);
    }

    fn open_approval(&self) -> Value {
        let mut packet = self.done();
        if packet["step"] == "questions" {
            packet = self.done();
        }
        assert_eq!(packet["step"], "plan-approval", "{packet}");
        packet
    }

    fn set_command(&self, command: &str) {
        let path = self.top.join(CONFIG);
        let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        config["test"] = json!({"command":command});
        fs::write(path, config.to_string()).unwrap();
        self.commit(CONFIG);
    }
}

#[test]
fn committed_answer_is_recovered_after_state_rollback() {
    let run = Run::new(steps::planning(), None);
    assert_eq!(run.done()["questions"][0]["id"], "test-command");
    let repo = git::discover(&run.top).unwrap();
    let state = adlc_core::state::run_dir(&repo.common_dir, &run.id).join("state.json");
    let original = fs::read(&state).unwrap();
    assert_eq!(run.answer("test-command", "npm test")["ok"], true);
    let commit = run.git(&["rev-parse", "HEAD"]);
    fs::write(&state, original).unwrap();
    let next = run.ask("next", json!({}));
    assert!(next["questions"].is_null(), "{next}");
    assert_eq!(run.git(&["rev-parse", "HEAD"]), commit);
    let approval = run.open_approval();
    assert!(
        approval["approvalPrompt"]["args"]["questions"][0]["question"]
            .as_str()
            .unwrap()
            .contains("Test command: `npm test`")
    );
}

#[test]
fn a_manual_commit_settles_the_pending_question_on_answer_or_done() {
    for op in ["answer", "done"] {
        let run = Run::new(steps::planning(), None);
        assert_eq!(run.done()["questions"][0]["id"], "test-command");
        run.set_command("node --test");
        let commit = run.git(&["rev-parse", "HEAD"]);
        let reply = run.ask(op, json!({"question":"test-command","text":"npm test"}));
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply["questions"].is_null(), "{reply}");
        assert_eq!(run.git(&["rev-parse", "HEAD"]), commit);
        let repo = git::discover(&run.top).unwrap();
        assert_eq!(
            adlc_core::state::load(&repo.common_dir, &run.id)
                .unwrap()
                .test_command_commit
                .as_deref(),
            Some(commit.as_str())
        );
    }
}

#[test]
fn approval_shows_a_corrected_command_and_rejects_the_old_prompt() {
    let run = Run::new(steps::planning(), None);
    assert_eq!(run.done()["questions"][0]["id"], "test-command");
    let answer = run.answer("test-command", " \t npm test \t ");
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(run.top.join(CONFIG)).unwrap()).unwrap()["test"]
            ["command"],
        "npm test"
    );
    run.open_approval();
    let first = run.forwarded_next();
    run.set_command("node --test");
    let second = run.forwarded_next();
    assert!(
        second["approvalPrompt"]["args"]["questions"][0]["question"]
            .as_str()
            .unwrap()
            .contains("Test command: `node --test`")
    );
    let repo = git::discover(&run.top).unwrap();
    let latest = second["forward"].clone();
    for (packet, expected) in [(first, false), (second, true)] {
        let nonce = if expected {
            run.forwarded_next()["forward"].clone()
        } else {
            latest.clone()
        };
        approve::chat(
            &repo,
            &json!({"session":SESSION,"input":packet["approvalPrompt"]["args"],"answers":[["Approve"]],"nonces":[nonce]}),
        );
        assert_eq!(planning::has_approval(&run.top, &run.id).unwrap(), expected);
    }
}

#[test]
fn approval_question_shows_the_current_test_command_without_a_prompt() {
    let run = Run::new(steps::planning(), None);
    assert_eq!(run.done()["questions"][0]["id"], "test-command");
    assert_eq!(run.answer("test-command", "npm test")["ok"], true);
    let repo = git::discover(&run.top).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, &run.id);
    let mut state = adlc_core::state::load(&repo.common_dir, &run.id).unwrap();
    state.capabilities.insert("approvalPrompt".into(), false);
    adlc_core::state::save_atomic(&dir, &state).unwrap();

    let first = run.open_approval();
    assert!(first["approvalPrompt"].is_null(), "{first}");
    assert!(
        first["questions"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Test command: `npm test`"),
        "{first}"
    );
    run.set_command("node --test");
    let current = run.ask("next", json!({}));
    assert!(
        current["questions"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Test command: `node --test`"),
        "{current}"
    );
    assert!(
        current["instruction"]
            .as_str()
            .unwrap()
            .contains("or its notices changed"),
        "{current}"
    );
}

#[test]
fn legacy_repair_is_available_before_handover_and_only_by_scoped_tools() {
    let run = Run::new(steps::build_steps(), None);
    let repo = git::discover(&run.top).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, &run.id);
    adlc_packs::freeze::accept_planner_ticket(&run.top, &run.id, &dir).unwrap();
    let write_test = run.guard("write", json!({"filePath":"new.test.js"}));
    assert_eq!(write_test["decision"], "allow", "{write_test}");
    assert_eq!(
        run.done()["refusal"]["message"],
        "No test file changed since the run started."
    );
    fs::write(run.top.join("new.test.js"), "// Synthetic test\n").unwrap();
    run.guarded_commit("new.test.js");
    let missing = run.ask("next", json!({}));
    assert_eq!(missing["dispatch"]["role"], "builder", "{missing}");
    assert_eq!(
        run.guard("write", json!({"filePath":CONFIG}))["decision"],
        "allow"
    );
    let outside = run.guard("write", json!({"filePath":"src/other.js"}));
    assert_eq!(outside["decision"], "deny", "{outside}");
    assert!(
        outside["next"].as_str().unwrap().contains("test.command"),
        "{outside}"
    );
    let refusal = run.done();
    let next = refusal["refusal"]["next"].as_str().unwrap();
    assert!(!next.contains("adlc-next init"), "{next}");
    assert!(next.contains(r#""test":{"command":"npm test"}"#), "{next}");
    for command in [
        "git commit -a -m fix",
        "git commit -am fix",
        "echo x > .adlc/config.json",
        "ln -s .adlc/config.json another.test.js",
    ] {
        assert_eq!(
            run.guard("bash", json!({"command":command}))["decision"],
            "deny",
            "{command}"
        );
    }
    #[cfg(unix)]
    {
        let alias = run.top.join("alias.test.js");
        std::os::unix::fs::symlink(CONFIG, &alias).unwrap();
        let args = json!({"filePath":"alias.test.js"});
        assert_eq!(run.guard("write", args.clone())["decision"], "deny");
        fs::remove_file(&alias).unwrap();
        fs::hard_link(run.top.join(CONFIG), &alias).unwrap();
        assert_eq!(run.guard("write", args)["decision"], "deny");
        fs::remove_file(alias).unwrap();
    }
    // This committed command becomes green once build creates the named file.
    let path = run.top.join(CONFIG);
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["test"] = json!({"command":"git ls-files --error-unmatch result.txt"});
    fs::write(path, config.to_string()).unwrap();
    run.guarded_commit(CONFIG);
    let configured = run.ask("next", json!({}));
    for field in ["instruction", "dispatch", "mayWrite"] {
        assert_eq!(missing[field], configured[field], "{field}");
    }
    assert_eq!(run.done()["step"], "build");
    fs::write(run.top.join("result.txt"), "Synthetic result\n").unwrap();
    let spec = run.top.join(format!(".adlc/changes/{}/spec.md", run.id));
    fs::write(
        spec,
        support::planning::SPEC.replace("cargo test", "git --version"),
    )
    .unwrap();
    run.commit(".");
    let reply = run.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
}

#[test]
fn git_c_writes_are_denied_during_test_command_repair() {
    let run = Run::new(steps::build_steps(), None);
    let repo = git::discover(&run.top).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, &run.id);
    adlc_packs::freeze::accept_planner_ticket(&run.top, &run.id, &dir).unwrap();
    fs::write(run.top.join("new.test.js"), "// Synthetic test\n").unwrap();
    run.guarded_commit("new.test.js");

    let config_edit = run.guard("write", json!({"filePath":CONFIG}));
    assert_eq!(config_edit["decision"], "allow", "{config_edit}");
    let add = run.guard("bash", json!({"command":format!("git add -- {CONFIG}")}));
    assert_eq!(add["decision"], "allow", "{add}");
    for command in [
        "git -C . rm -- new.test.js",
        "git -C . restore -- .adlc/config.json",
        "git -C . checkout -- .adlc/config.json",
    ] {
        let reply = run.guard("bash", json!({"command":command}));
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
    }
    let status = run.guard("bash", json!({"command":"git -C . status --short"}));
    assert_eq!(status["decision"], "allow", "{status}");
}

#[test]
fn repair_git_reads_are_guarded_and_root_only() {
    let run = Run::new(steps::build_steps(), None);
    let repo = git::discover(&run.top).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, &run.id);
    adlc_packs::freeze::accept_planner_ticket(&run.top, &run.id, &dir).unwrap();
    fs::write(run.top.join("new.test.js"), "// Synthetic test\n").unwrap();
    run.guarded_commit("new.test.js");
    fs::create_dir(run.top.join("nested")).unwrap();

    for tool in ["bash", "shell"] {
        for command in [
            "git status",
            "git status --short",
            "git -C . status",
            "git -C . status --short",
            "git -C . -C . status",
            "git --no-pager status",
            "git status --branch",
            "git status --short --ignored",
            "git status;",
            "git status # comment",
            "git status\n",
            "git 'status'",
            "git status | cat",
            "cat package.json",
            "git status --short | head; git log --oneline -5; git branch --show-current; git worktree list",
        ] {
            for workdir in [None, Some("."), run.top.to_str()] {
                let reply = run.guard(tool, json!({"command":command,"workdir":workdir}));
                assert_eq!(reply["decision"], "allow", "{tool} {command}: {reply}");
            }
        }
        for command in [
            "git -C .. status",
            "git -C nested status",
            "git -c core.pager=cat status",
            "git status > new.test.js",
            "git status >/dev/null",
            "git status 2>&1",
            "git status < package.json",
            "git status && echo x > new.test.js",
            "git worktree add other",
            "git worktree prune",
            "git status &",
            "git status $(printf -- --short)",
            "GIT_DIR=.git git status",
            "HOME=. git status",
            "env git status",
            "command git status",
            "sh -c 'git status'",
            "cargo test",
        ] {
            let reply = run.guard(tool, json!({"command":command}));
            assert_eq!(reply["decision"], "deny", "{tool} {command}: {reply}");
        }
        for workdir in ["nested", ".."] {
            let reply = run.guard(
                tool,
                json!({"command":"git status --short","workdir":workdir}),
            );
            assert_eq!(reply["decision"], "deny", "{tool} {workdir}: {reply}");
        }
        let invalid = run.guard(tool, json!({"command":"git status","workdir":42}));
        assert_eq!(invalid["decision"], "deny", "{invalid}");
    }
    let child = support::handle(
        &run.engine,
        &json!({"op":"tool-before","session":"child","parentSession":SESSION,"tool":"bash","args":{"command":"git -C . status --short"}}),
    );
    assert_eq!(child["decision"], "allow", "{child}");
}

#[test]
fn legacy_build_raises_trust_root_and_reopens_plan_approval() {
    let run = Run::new(steps::builtin(), None);
    let spec = format!(".adlc/changes/{}/spec.md", run.id);
    fs::write(
        run.top.join(&spec),
        support::planning::SPEC.replace("cargo test", "git --version"),
    )
    .unwrap();
    run.commit(&spec);
    assert_eq!(run.done()["questions"][0]["id"], "test-command");
    let repo = git::discover(&run.top).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, &run.id);
    // Resume the state an older binary would have left after completing plan.
    let mut state = adlc_core::state::load(&repo.common_dir, &run.id).unwrap();
    state.questions.clear();
    state.waiting_for = adlc_core::state::WaitingFor::Agent;
    state.open += 1;
    adlc_core::state::save_atomic(&dir, &state).unwrap();
    run.open_approval();
    let approval = run.forwarded_next();
    approve::chat(
        &repo,
        &json!({"session":SESSION,"input":approval["approvalPrompt"]["args"],"answers":[["Approve"]],"nonces":[approval["forward"]]}),
    );
    assert_eq!(run.done()["step"], "test-first");
    fs::write(run.top.join("new.test.js"), "// Synthetic test\n").unwrap();
    run.guarded_commit("new.test.js");
    assert_eq!(
        run.done()["refusal"]["message"],
        "The repository has no test.command."
    );
    run.set_command("git ls-files --error-unmatch result.txt");
    let build = run.done();
    assert_eq!(build["step"], "build", "{build}");
    fs::write(run.top.join("result.txt"), "Synthetic result\n").unwrap();
    run.commit("result.txt");
    // The config change after approval raises trust-root-change, which the
    // earlier approval does not record, so plan approval reopens (contract §5).
    let reopened = run.done();
    assert_eq!(reopened["step"], "plan-approval", "{reopened}");
    let signal = run.ask("why", json!({"step":"trust-root-change"}));
    assert_eq!(signal["present"], true, "{signal}");
    assert!(!planning::has_approval(&run.top, &run.id).unwrap());
    let approval = run.forwarded_next();
    approve::chat(
        &repo,
        &json!({"session":SESSION,"input":approval["approvalPrompt"]["args"],"answers":[["Approve"]],"nonces":[approval["forward"]]}),
    );
    assert!(planning::has_approval(&run.top, &run.id).unwrap());
    let checks = run.done();
    assert_eq!(checks["step"], "static-checks", "{checks}");
    let after_checks = run.done();
    assert_eq!(after_checks["step"], "mutation", "{after_checks}");
}

#[test]
fn dirty_test_config_is_in_scope_during_legacy_repair() {
    let run = Run::new(steps::builtin(), None);
    let spec = format!(".adlc/changes/{}/spec.md", run.id);
    fs::write(
        run.top.join(&spec),
        support::planning::SPEC.replace("cargo test", "git --version"),
    )
    .unwrap();
    run.commit(&spec);
    assert_eq!(run.done()["questions"][0]["id"], "test-command");
    let repo = git::discover(&run.top).unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, &run.id);
    // Resume the state an older binary would have left after completing plan.
    let mut state = adlc_core::state::load(&repo.common_dir, &run.id).unwrap();
    state.questions.clear();
    state.waiting_for = adlc_core::state::WaitingFor::Agent;
    state.open += 1;
    adlc_core::state::save_atomic(&dir, &state).unwrap();
    run.open_approval();
    let approval = run.forwarded_next();
    approve::chat(
        &repo,
        &json!({"session":SESSION,"input":approval["approvalPrompt"]["args"],"answers":[["Approve"]],"nonces":[approval["forward"]]}),
    );
    assert_eq!(run.done()["step"], "test-first");
    let path = run.top.join(CONFIG);
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["test"] = json!({"command":"node --test"});
    fs::write(path, config.to_string()).unwrap();
    let allowed = run.guard("bash", json!({"command":"git add -- .adlc/config.json"}));
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    let reply = run.done();
    assert_eq!(reply["refusal"]["code"], "uncommitted-changes", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        "Cannot record test-first with uncommitted changes: .adlc/config.json.",
        "{reply}"
    );
    assert_eq!(
        reply["refusal"]["next"], "Commit or remove these changes, then retry done.",
        "{reply}"
    );
}

#[test]
fn filling_an_empty_test_section_preserves_crlf() {
    let run = Run::new(steps::planning(), None);
    fs::write(run.top.join(CONFIG), "{\r\n  \"test\": {}\r\n}\r\n").unwrap();
    run.commit(CONFIG);
    assert_eq!(run.done()["questions"][0]["id"], "test-command");
    assert_eq!(run.answer("test-command", "npm test")["ok"], true);
    let config = fs::read_to_string(run.top.join(CONFIG)).unwrap();
    assert!(config.contains("\r\n"));
    assert!(!config.replace("\r\n", "").contains('\n'));
}

#[test]
fn test_command_is_committed_before_approval_and_keeps_the_trust_root_signal() {
    let run = Run::new(steps::builtin(), None);
    let question = run.done();
    assert_eq!(question["step"], "plan", "{question}");
    assert_eq!(question["questions"][0]["id"], "test-command", "{question}");
    assert_eq!(question["questions"][0]["options"], json!(["npm test"]));
    assert_eq!(question["questions"][0]["recommended"], "npm test");
    assert_eq!(question["questions"].as_array().unwrap().len(), 1);
    let before = run.git(&["rev-parse", "HEAD"]);
    let repo = git::discover(&run.top).unwrap();
    let original_base = adlc_core::state::load(&repo.common_dir, &run.id)
        .unwrap()
        .signal_base;
    fs::write(run.top.join("unrelated.txt"), "leave staged\n").unwrap();
    run.git(&["add", "--", "unrelated.txt"]);

    let answer = run.answer("test-command", "npm test");
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(
        run.git(&["rev-list", "--count", &format!("{before}..HEAD")]),
        "1"
    );
    assert_eq!(
        run.git(&["log", "-1", "--format=%s"]),
        "chore(adlc): set test.command"
    );
    assert_eq!(run.git(&["diff", "--name-only", &before, "HEAD"]), CONFIG);
    assert_eq!(
        run.git(&["diff", "--cached", "--name-only"]),
        "unrelated.txt"
    );
    let state = adlc_core::state::load(&repo.common_dir, &run.id).unwrap();
    let commit = run.git(&["rev-parse", "HEAD"]);
    assert_eq!(state.test_command_commit.as_deref(), Some(commit.as_str()));
    assert_eq!(state.signal_base, original_base);
    let log = adlc_core::state::run_dir(&repo.common_dir, &run.id).join("log.jsonl");
    assert!(fs::read_to_string(log).unwrap().lines().any(|line| {
        let event: Value = serde_json::from_str(line).unwrap();
        event["event"] == "test-command-committed" && event["commit"] == commit
    }));
    run.git(&["restore", "--staged", "--", "unrelated.txt"]);
    fs::remove_file(run.top.join("unrelated.txt")).unwrap();
    let config: Value = serde_json::from_slice(&fs::read(run.top.join(CONFIG)).unwrap()).unwrap();
    assert_eq!(
        config,
        json!({"signing":{"mode":"unsigned"},"unrelated":{"keep":true},"test":{"command":"npm test"}})
    );
    let mut packet = run.done();
    if packet["step"] == "questions" {
        packet = run.done();
    }
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    let signal = run.ask("why", json!({"step":"trust-root-change"}));
    assert_eq!(signal["present"], true, "{signal}");

    let forwarded = run.forwarded_next();
    let input = &packet["approvalPrompt"]["args"];
    let prompt = input["questions"][0]["question"].as_str().unwrap();
    let line = "\n\nTest command: `npm test`";
    assert!(prompt.contains(line), "{prompt}");
    let mut omitted = input.clone();
    omitted["questions"][0]["question"] = json!(prompt.replace(line, ""));
    approve::chat(
        &repo,
        &json!({"session":SESSION,"input":omitted,"answers":[["Approve"]],"nonces":[forwarded["forward"]]}),
    );
    assert!(!planning::has_approval(&run.top, &run.id).unwrap());
    let forwarded = run.forwarded_next();
    let approved = approve::chat(
        &repo,
        &json!({"session":SESSION,"input":input,"answers":[["Approve"]],"nonces":[forwarded["forward"]]}),
    );
    assert!(
        planning::has_approval(&run.top, &run.id).unwrap(),
        "{approved}"
    );
    let next = run.done();
    assert_eq!(next["step"], "test-first", "{next}");
}

#[test]
fn configured_test_commands_leave_the_approval_prompt_unchanged() {
    for test in [
        json!({"command":"npm test"}),
        json!({"command":"npm test","scopes":[{"paths":["src/**"],"command":"node --test"}]}),
    ] {
        let run = Run::new(steps::planning(), Some(test));
        let plan = run.done();
        assert_eq!(plan["step"], "questions", "{plan}");
        assert!(plan["questions"].is_null(), "{plan}");
        let approval = run.done();
        assert_eq!(approval["step"], "plan-approval", "{approval}");
        let repo = git::discover(&run.top).unwrap();
        let spec = repo.top.join(format!(".adlc/changes/{}/spec.md", run.id));
        let covered = planning::covered_plan(&run.top, &run.id).unwrap();
        assert_eq!(
            approval["approvalPrompt"]["args"],
            approve::prompt(&spec, Some("Export rows"), &covered)
        );
    }
}

#[test]
fn test_command_answer_rejects_empty_multiline_and_dirty_config() {
    let run = Run::new(steps::planning(), None);
    let question = run.done();
    assert_eq!(question["questions"][0]["id"], "test-command", "{question}");
    let before = run.git(&["rev-parse", "HEAD"]);
    for bad in ["", "   ", "npm test\nnode --test", "npm\ttest"] {
        assert_eq!(
            run.answer("test-command", bad)["refusal"]["code"],
            "not-an-answer"
        );
        assert_eq!(
            run.ask("next", json!({}))["questions"],
            question["questions"]
        );
    }
    let original = fs::read_to_string(run.top.join(CONFIG)).unwrap();
    fs::write(run.top.join(CONFIG), format!("{original}\n")).unwrap();
    let dirty = run.answer("test-command", "node --test");
    assert_eq!(dirty["refusal"]["code"], "uncommitted-changes", "{dirty}");
    assert_eq!(
        fs::read_to_string(run.top.join(CONFIG)).unwrap(),
        format!("{original}\n")
    );
    assert_eq!(run.git(&["rev-parse", "HEAD"]), before);
    fs::write(run.top.join(CONFIG), original).unwrap();
    let answer = run.answer("test-command", "node --test");
    assert_eq!(answer["ok"], true, "{answer}");
}

#[test]
fn eval_answers_the_test_command_through_its_question_policy() {
    let outer = adlc_conformance::target_scratch!("test-command-eval");
    let run = Run::with_engine(None, |top| {
        let folder = outer.join("eval");
        fs::create_dir(&folder).unwrap();
        let path = folder.canonicalize().unwrap().join("config.json");
        fs::write(&path, r#"{"schema":"adlc.eval/1","questions":{"policy":"script","answers":[{"id":"test-command","answer":"node --test"}]}}"#).unwrap();
        let mode = adlc_core::eval::EvalMode::load(top, &path).unwrap();
        Engine::new(top.into(), steps::planning()).with_eval(Some(mode))
    });
    let reply = run.done();
    assert_eq!(reply["waitingFor"], "agent", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert_eq!(reply["interventions"]["questions"]["script"], 1, "{reply}");
    let config: Value = serde_json::from_slice(&fs::read(run.top.join(CONFIG)).unwrap()).unwrap();
    assert_eq!(config["test"]["command"], "node --test");
    assert_eq!(run.done()["step"], "questions");
}

#[test]
fn legacy_test_first_handover_allows_only_the_test_config_fix() {
    // No config at the freeze base: this scenario pins the init suggestion.
    let run = Run::with_config(None, false, |top| {
        Engine::new(top.into(), steps::build_steps())
    });
    let repo = git::discover(&run.top).unwrap();
    let state_dir = adlc_core::state::run_dir(&repo.common_dir, &run.id);
    adlc_packs::freeze::accept_planner_ticket(&run.top, &run.id, &state_dir).unwrap();
    fs::write(run.top.join("new.test.js"), "// Synthetic failing test\n").unwrap();
    run.commit("new.test.js");
    // A directory is denied even while a missing config can be created.
    fs::create_dir(run.top.join(CONFIG)).unwrap();
    assert_eq!(
        run.guard("write", json!({"filePath":CONFIG}))["decision"],
        "deny"
    );
    fs::remove_dir(run.top.join(CONFIG)).unwrap();
    for _ in 0..3 {
        let refusal = run.done();
        let next = refusal["refusal"]["next"].as_str().unwrap();
        assert!(
            next.contains("`adlc-next init`") && next.contains("`npm test`"),
            "{refusal}"
        );
    }
    let handover = run.ask("next", json!({}));
    assert_eq!(
        handover["questions"][0]["id"], "handover-test-first",
        "{handover}"
    );
    assert!(
        handover["questions"][0]["text"]
            .as_str()
            .unwrap()
            .contains("`npm test`"),
        "{handover}"
    );
    assert_eq!(
        handover["mayWrite"],
        json!(adlc_packs::steps::may_write_test_first_step())
    );
    assert_eq!(
        run.guard("write", json!({"filePath":CONFIG}))["decision"],
        "allow"
    );
    for (path, decision) in [("src/other.js", "deny"), ("new.test.js", "allow")] {
        assert_eq!(
            run.guard("write", json!({"filePath":path}))["decision"],
            decision
        );
    }
    for command in [
        format!("git add -- {CONFIG}"),
        format!("git commit -m fix -- {CONFIG}"),
    ] {
        assert_eq!(
            run.guard("bash", json!({"command":command}))["decision"],
            "allow"
        );
    }
    assert_eq!(
        run.guard(
            "bash",
            json!({"command":format!("git add -- {CONFIG} src/other.js")})
        )["decision"],
        "deny"
    );
    #[cfg(unix)]
    {
        let path = run.top.join(CONFIG);
        let backup = run.top.join(".adlc/config-backup.json");
        fs::write(&path, "{}").unwrap();
        fs::rename(&path, &backup).unwrap();
        std::os::unix::fs::symlink(&backup, &path).unwrap();
        assert_eq!(
            run.guard("write", json!({"filePath":CONFIG}))["decision"],
            "deny"
        );
        fs::remove_file(&path).unwrap();
        fs::rename(backup, path).unwrap();
    }
    fs::write(run.top.join(CONFIG), "{}").unwrap();
    let original: Value = serde_json::from_slice(&fs::read(run.top.join(CONFIG)).unwrap()).unwrap();
    let mut config = original.clone();
    config["test"] = json!({"command":"git rev-parse --verify refs/heads/nonexistent"});
    config["unrelated"]["keep"] = json!(false);
    fs::write(run.top.join(CONFIG), config.to_string()).unwrap();
    run.commit(CONFIG);
    assert_eq!(run.answer("handover-test-first", "retry")["ok"], true);
    let refused = run.done();
    assert_eq!(refused["refusal"]["code"], "not-ready", "{refused}");
    config["unrelated"] = original["unrelated"].clone();
    if original.get("unrelated").is_none() {
        config.as_object_mut().unwrap().remove("unrelated");
    }
    fs::write(run.top.join(CONFIG), config.to_string()).unwrap();
    run.commit(CONFIG);
    let next = run.done();
    assert_eq!(next["step"], "build", "{next}");
}

#[test]
fn runs_without_test_first_do_not_ask_for_a_test_command() {
    // The fixture table has no test-first or base-proof step.
    let run = Run::new(steps::signals_fixture(), None);
    let plan = run.done();
    assert!(plan["questions"].is_null(), "{plan}");
    assert_ne!(plan["step"], "plan", "{plan}");
}
