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
}

impl Run {
    fn new(table: steps::StepTable, test: Option<Value>) -> Self {
        Self::with_engine(test, |top| Engine::new(top.into(), table))
    }

    fn with_engine(test: Option<Value>, engine: impl FnOnce(&Path) -> Engine) -> Self {
        let top = support::scratch_repo("test-command");
        fs::create_dir(top.join(".adlc")).unwrap();
        let mut config = json!({"signing":{"mode":"unsigned"},"unrelated":{"keep":true}});
        if let Some(test) = test {
            config["test"] = test;
        }
        fs::write(top.join(CONFIG), config.to_string()).unwrap();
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

    let input = &packet["approvalPrompt"]["args"];
    let prompt = input["questions"][0]["question"].as_str().unwrap();
    let line = "\n\nTest command: `npm test`";
    assert!(prompt.contains(line), "{prompt}");
    let mut omitted = input.clone();
    omitted["questions"][0]["question"] = json!(prompt.replace(line, ""));
    approve::chat(
        &repo,
        &json!({"session":SESSION,"input":omitted,"answers":[["Approve"]]}),
    );
    assert!(!planning::has_approval(&run.top, &run.id).unwrap());
    let approved = approve::chat(
        &repo,
        &json!({"session":SESSION,"input":input,"answers":[["Approve"]]}),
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
    for bad in ["", "   ", "npm test\n", "npm\ttest"] {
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
    let run = Run::with_engine(None, |top| {
        let folder = top.with_extension("eval");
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
    let run = Run::new(steps::build_steps(), None);
    let repo = git::discover(&run.top).unwrap();
    let state_dir = adlc_core::state::run_dir(&repo.common_dir, &run.id);
    adlc_packs::freeze::accept_planner_ticket(&run.top, &run.id, &state_dir).unwrap();
    fs::write(run.top.join("new.test.js"), "// Synthetic failing test\n").unwrap();
    run.commit("new.test.js");
    assert_eq!(
        run.guard("write", json!({"filePath":CONFIG}))["decision"],
        "deny"
    );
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
    assert_eq!(handover["mayWrite"], json!([CONFIG]));
    assert_eq!(
        run.guard("write", json!({"filePath":CONFIG}))["decision"],
        "allow"
    );
    for path in ["src/other.js", "new.test.js"] {
        assert_eq!(
            run.guard("write", json!({"filePath":path}))["decision"],
            "deny"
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
            json!({"command":format!("git add -- {CONFIG} new.test.js")})
        )["decision"],
        "deny"
    );
    #[cfg(unix)]
    {
        let path = run.top.join(CONFIG);
        let backup = run.top.join(".adlc/config-backup.json");
        fs::rename(&path, &backup).unwrap();
        std::os::unix::fs::symlink(&backup, &path).unwrap();
        assert_eq!(
            run.guard("write", json!({"filePath":CONFIG}))["decision"],
            "deny"
        );
        fs::remove_file(&path).unwrap();
        fs::rename(backup, path).unwrap();
    }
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
    fs::write(run.top.join(CONFIG), config.to_string()).unwrap();
    run.commit(CONFIG);
    let next = run.done();
    assert_eq!(next["step"], "build", "{next}");
}
