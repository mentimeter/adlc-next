use crate::support;

use adlc::{approve, engine::Engine, git, planning, steps};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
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
        let mut config = json!({"signing":{"mode":"unsigned"},"unrelated":{"keep":true},"testFirst":{"mode":"on"}});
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
        // Without a config, only the owner's words keep test-first on.
        let start = if has_config {
            run.ask("start", json!({"request":"Export rows as readable text","capabilities":{"approvalPrompt":true}}))
        } else {
            run.ask("start", json!({"request":"Export rows as readable text with test-first","capabilities":{"approvalPrompt":true},"overrides":[{"key":"testFirst.mode","value":"on","quote":"with test-first"}]}))
        };
        run.id = start["run"]
            .as_str()
            .unwrap_or_else(|| panic!("{start}"))
            .into();
        support::planning::write_plan(&run.top, &run.id);
        run.commit(&format!(
            ".adlc/changes/{}",
            adlc_evidence::run_folder::name(&run.id, None)
        ));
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
        let out = adlc_conformance::test_env::git()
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
        let subject = if path.starts_with(".adlc/changes/") {
            "chore(plan): synthetic fixture"
        } else {
            "Synthetic fixture"
        };
        self.git(&["commit", "-m", subject, "--", path]);
    }

    fn done(&self) -> Value {
        self.ask("done", json!({}))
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
    let state = adlc::state::run_dir(&repo.common_dir, &run.id).join("state.json");
    let original = fs::read(&state).unwrap();
    assert_eq!(run.answer("test-command", "npm test")["ok"], true);
    let commit = run.git(&["rev-parse", "HEAD"]);
    fs::write(&state, original).unwrap();
    let next = run.ask("next", json!({}));
    assert!(next["questions"].is_null(), "{next}");
    assert_eq!(run.git(&["rev-parse", "HEAD"]), commit);
    let approval = run.open_approval();
    assert!(
        approval["questions"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Test command: `npm test`")
    );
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
        second["questions"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Test command: `node --test`")
    );
    let repo = git::discover(&run.top).unwrap();
    // The prompt shown before the command changed holds only its own, older nonce: the
    // adapter forwards the nonces issued before a prompt opened.
    for (packet, expected) in [(first, false), (second, true)] {
        let nonce = if expected {
            run.forwarded_next()["forward"].clone()
        } else {
            packet["forward"].clone()
        };
        approve::chat(
            &repo,
            &json!({"session":SESSION,"input":packet["approvalPrompt"]["args"],"answers":[["Approve"]],"nonces":[nonce]}),
        );
        assert_eq!(planning::has_approval(&run.top, &run.id).unwrap(), expected);
    }
}

#[test]
fn legacy_repair_is_available_before_handover_and_only_by_scoped_tools() {
    let run = Run::new(steps::build_steps(), None);
    let repo = git::discover(&run.top).unwrap();
    let dir = adlc::state::run_dir(&repo.common_dir, &run.id);
    adlc_packs::test_record::accept_planner_ticket(
        &run.top,
        &adlc_evidence::run_folder::name(&run.id, None),
        &dir,
    )
    .unwrap();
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
    for field in ["instruction", "mayWrite"] {
        assert_eq!(missing[field], configured[field], "{field}");
    }
    // The refused done in between counts a try, so only the title's try number moves.
    let (mut before, mut after) = (missing["dispatch"].clone(), configured["dispatch"].clone());
    assert_eq!(
        before["title"], "P3 Test · Write tests (try 2)",
        "{missing}"
    );
    assert_eq!(
        after["title"], "P3 Test · Write tests (try 3)",
        "{configured}"
    );
    before["title"] = Value::Null;
    after["title"] = Value::Null;
    assert_eq!(before, after);
    assert_eq!(run.done()["step"], "build");
    fs::write(run.top.join("result.txt"), "Synthetic result\n").unwrap();
    let spec = run.top.join(format!(
        ".adlc/changes/{}/spec.md",
        adlc_evidence::run_folder::name(&run.id, None)
    ));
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
    let dir = adlc::state::run_dir(&repo.common_dir, &run.id);
    adlc_packs::test_record::accept_planner_ticket(
        &run.top,
        &adlc_evidence::run_folder::name(&run.id, None),
        &dir,
    )
    .unwrap();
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
    let dir = adlc::state::run_dir(&repo.common_dir, &run.id);
    adlc_packs::test_record::accept_planner_ticket(
        &run.top,
        &adlc_evidence::run_folder::name(&run.id, None),
        &dir,
    )
    .unwrap();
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
fn legacy_build_raises_trust_root_and_keeps_the_plan_approval() {
    let run = Run::new(steps::builtin(), None);
    let spec = format!(
        ".adlc/changes/{}/spec.md",
        adlc_evidence::run_folder::name(&run.id, None)
    );
    fs::write(
        run.top.join(&spec),
        support::planning::SPEC.replace("cargo test", "git --version"),
    )
    .unwrap();
    run.commit(&spec);
    assert_eq!(run.done()["questions"][0]["id"], "test-command");
    let repo = git::discover(&run.top).unwrap();
    let dir = adlc::state::run_dir(&repo.common_dir, &run.id);
    // Resume the state an older binary would have left after completing plan.
    let mut state = adlc::state::load(&repo.common_dir, &run.id).unwrap();
    state.questions.clear();
    state.waiting_for = adlc::state::WaitingFor::Agent;
    state.open += 1;
    adlc::state::save_atomic(&dir, &state).unwrap();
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
    // The config change after approval raises trust-root-change. The approval of the same
    // plan carries over, so the run goes on (contract §5, "Signals after approval").
    let checks = run.done();
    assert_eq!(checks["step"], "static-checks", "{checks}");
    let signal = run.ask("why", json!({"step":"trust-root-change"}));
    assert_eq!(signal["present"], true, "{signal}");
    assert!(planning::has_approval(&run.top, &run.id).unwrap());
    let after_checks = run.done();
    assert_eq!(after_checks["step"], "mutation", "{after_checks}");
}

#[test]
fn dirty_test_config_is_in_scope_during_legacy_repair() {
    let run = Run::new(steps::builtin(), None);
    let spec = format!(
        ".adlc/changes/{}/spec.md",
        adlc_evidence::run_folder::name(&run.id, None)
    );
    fs::write(
        run.top.join(&spec),
        support::planning::SPEC.replace("cargo test", "git --version"),
    )
    .unwrap();
    run.commit(&spec);
    assert_eq!(run.done()["questions"][0]["id"], "test-command");
    let repo = git::discover(&run.top).unwrap();
    let dir = adlc::state::run_dir(&repo.common_dir, &run.id);
    // Resume the state an older binary would have left after completing plan.
    let mut state = adlc::state::load(&repo.common_dir, &run.id).unwrap();
    state.questions.clear();
    state.waiting_for = adlc::state::WaitingFor::Agent;
    state.open += 1;
    adlc::state::save_atomic(&dir, &state).unwrap();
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
    let original_base = adlc::state::load(&repo.common_dir, &run.id)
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
    let state = adlc::state::load(&repo.common_dir, &run.id).unwrap();
    let commit = run.git(&["rev-parse", "HEAD"]);
    assert_eq!(state.test_command_commit.as_deref(), Some(commit.as_str()));
    assert_eq!(state.signal_base, original_base);
    let log = adlc::state::run_dir(&repo.common_dir, &run.id).join("log.jsonl");
    assert!(fs::read_to_string(log).unwrap().lines().any(|line| {
        let event: Value = serde_json::from_str(line).unwrap();
        event["event"] == "test-command-committed" && event["commit"] == commit
    }));
    run.git(&["restore", "--staged", "--", "unrelated.txt"]);
    fs::remove_file(run.top.join("unrelated.txt")).unwrap();
    let text = fs::read_to_string(run.top.join(CONFIG)).unwrap();
    let config: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        config,
        json!({"signing":{"mode":"unsigned"},"unrelated":{"keep":true},"testFirst":{"mode":"on"},"test":{"command":"npm test"}})
    );
    assert!(
        text.find("\"signing\"") < text.find("\"test\"")
            && text.find("\"test\"") < text.find("\"unrelated\""),
        "{text}"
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
    // The notice is in the reply text, once; the one-line prompt does not repeat it.
    let text = packet["questions"][0]["text"].as_str().unwrap();
    assert!(text.contains(line), "{text}");
    assert!(!prompt.contains(line), "{prompt}");
    let mut altered = input.clone();
    altered["questions"][0]["question"] = json!(format!("{prompt}{line}"));
    approve::chat(
        &repo,
        &json!({"session":SESSION,"input":altered,"answers":[["Approve"]],"nonces":[forwarded["forward"]]}),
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
fn legacy_test_first_handover_allows_only_the_test_config_fix() {
    // No config at the freeze base: this scenario pins the init suggestion.
    let run = Run::with_config(None, false, |top| {
        Engine::new(top.into(), steps::build_steps())
    });
    let repo = git::discover(&run.top).unwrap();
    let state_dir = adlc::state::run_dir(&repo.common_dir, &run.id);
    adlc_packs::test_record::accept_planner_ticket(
        &run.top,
        &adlc_evidence::run_folder::name(&run.id, None),
        &state_dir,
    )
    .unwrap();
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
        json!(adlc_packs::steps::may_write_test_first())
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
