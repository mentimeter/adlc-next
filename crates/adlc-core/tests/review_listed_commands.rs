#[path = "../../adlc-review/tests/support/mod.rs"]
mod support;

use adlc_core::{
    engine::Engine,
    steps::{Outcome, Step, StepTable},
};
use adlc_review::{
    state::{Phase, State, save_kind},
    step::Kind,
};
use serde_json::{Value, json};
use support::{Repo, git};

const TEST: &str = "node --test test/a.test.js";

struct Fixture {
    engine: Engine,
    repo: Repo,
}

impl Fixture {
    fn new(step: &'static str, config: Value) -> Self {
        let repo = Repo::default();
        let engine = Engine::new(
            repo.top.clone(),
            StepTable::new(
                [step, "plan"]
                    .into_iter()
                    .map(|id| Step {
                        id,
                        instruction: "Run the check.",
                        may_write: &[],
                        why: "Synthetic step",
                        check: |_| Outcome::Pass,
                        dispatch: None,
                    })
                    .collect(),
            )
            .unwrap(),
        );
        let fixture = Self { engine, repo };
        let run = fixture.start("reviewer");
        if matches!(step, "review" | "second-opinion") {
            save_kind(
                &fixture.repo.top.join(format!(".git/adlc-next/runs/{run}")),
                &State {
                    schema: "adlc.review/1".into(),
                    round: 1,
                    limit: 1,
                    phase: Phase::Verifying,
                    from: fixture.repo.base.clone(),
                    to: fixture.repo.base.clone(),
                    documents_from: fixture.repo.base.clone(),
                    snapshot_commit: None,
                    reviewers: vec![],
                    chosen: vec![],
                    may_write: vec![],
                    frozen: vec![],
                    results: vec![],
                    history: vec![],
                    verdicts: vec![],
                    follow_ups: vec![],
                    confirmed: vec![],
                    evidence: vec![],
                    statement_written: false,
                    owner_reason: None,
                    not_run_reason: None,
                    resolution_note: None,
                    rounds_limit_from: None,
                    granted_rounds: 0,
                },
                Kind::for_step(step),
            )
            .unwrap();
        }
        fixture.repo.write(".adlc/config.json", &config.to_string());
        fixture
    }

    fn start(&self, session: &str) -> String {
        let reply = self
            .engine
            .handle(&json!({"op":"start","session":session,"request":"Check a synthetic change"}));
        assert_eq!(reply["ok"], true, "{reply}");
        reply["run"].as_str().unwrap().into()
    }

    fn shell(&self, command: &str, workdir: Option<&str>) -> Value {
        self.engine.handle(&json!({
            "op":"tool-before", "session":"verifier", "parentSession":"reviewer",
            "tool":"bash", "args":{"command":command, "workdir":workdir}
        }))
    }

    fn assert_shell(&self, command: &str, expected: &str) {
        let reply = self.shell(command, None);
        assert_eq!(reply["decision"], expected, "{command}: {reply}");
    }
}

fn with_test(step: &'static str, command: &str) -> Fixture {
    Fixture::new(step, json!({"test":{"command":command}}))
}

#[test]
fn review_allows_configured_test_command() {
    with_test("review", TEST).assert_shell(TEST, "allow");
}

#[test]
fn second_opinion_allows_configured_test_command() {
    with_test("second-opinion", TEST).assert_shell(TEST, "allow");
}

#[test]
fn review_allows_test_scope_command() {
    Fixture::new(
        "review",
        json!({"test":{"command":"node --test","scopes":[{"paths":["src/**"],"command":TEST}]}}),
    )
    .assert_shell(TEST, "allow");
}

#[test]
fn review_matches_words_not_quoting() {
    with_test("review", "node --test 'a b.js'").assert_shell("node --test \"a b.js\"", "allow");
}

#[test]
fn review_honors_configured_assignment() {
    let fixture = with_test("review", "NODE_ENV=test node --test");
    fixture.assert_shell("NODE_ENV='test' node --test", "allow");
    for command in [
        "node --test",
        "FOO=1 NODE_ENV=test node --test",
        "'NODE_ENV=test' node --test",
    ] {
        fixture.assert_shell(command, "deny");
    }
}

#[test]
fn review_denies_extra_args() {
    let reply = with_test("review", TEST).shell(&format!("{TEST} --eval x"), None);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .contains("Cannot find what this shell command writes"),
        "{reply}"
    );
}

#[test]
fn review_denies_unlisted_node() {
    with_test("review", TEST).assert_shell("node -e 'console.log(1)'", "deny");
}

#[test]
fn review_denies_chained_listed_command() {
    let fixture = with_test("review", TEST);
    for suffix in [
        " && touch x",
        " || true",
        "; rm x",
        " | tee out",
        " > out",
        " < in",
        " $(printf x)",
        " &",
        ";",
    ] {
        fixture.assert_shell(&format!("{TEST}{suffix}"), "deny");
    }
    fixture.repo.write("sub/file", "");
    fixture.assert_shell(&format!("cd sub && {TEST}"), "deny");
}

#[test]
fn review_denies_listed_command_outside_root() {
    let fixture = with_test("review", TEST);
    fixture.repo.write("sub/file", "");
    let reply = fixture.shell(TEST, Some("sub"));
    assert_eq!(reply["decision"], "deny", "{reply}");
    let reply = fixture.shell(TEST, Some("."));
    assert_eq!(reply["decision"], "allow", "{reply}");
}

#[test]
fn review_static_check_files() {
    let fixture = Fixture::new(
        "review",
        json!({"staticChecks":{"typescript/typecheck":"node lint.js {files}"}}),
    );
    fixture.repo.write("src/a.ts", "");
    fixture.repo.write("src/b.ts", "");
    fixture.repo.write("-fix.ts", "");
    fixture.assert_shell("node lint.js src/a.ts src/b.ts", "allow");
    for args in [
        "src/a.ts --fix",
        "-fix.ts",
        "src/../src/a.ts",
        "../x.js",
        "src/missing.ts",
        "src",
        "src/*.ts",
        ".git/config",
        "",
    ] {
        fixture.assert_shell(&format!("node lint.js {args}"), "deny");
    }
}

#[test]
fn review_unreadable_config_lists_nothing() {
    let fixture = with_test("review", TEST);
    fixture.repo.write(".adlc/config.json", "{");
    fixture.assert_shell(TEST, "deny");
}

#[test]
fn review_unsplittable_config_lists_nothing() {
    Fixture::new(
        "review",
        json!({"test":{"command":TEST,"scopes":[{"paths":["src/**"],"command":"node --test '"}]}}),
    )
    .assert_shell(TEST, "deny");
}

#[test]
fn plan_approval_still_denies_test_command() {
    for step in ["plan-approval", "questions"] {
        with_test(step, TEST).assert_shell(TEST, "deny");
    }
}

#[test]
fn listed_command_needs_every_run() {
    let fixture = with_test("review", TEST);
    fixture.assert_shell(TEST, "allow");
    git(&fixture.repo.top, &["branch", "other"]);
    git(&fixture.repo.top, &["switch", "other"]);
    git(&fixture.repo.top, &["restore", ".adlc/config.json"]);
    let run = fixture.start("verifier");
    let store = fixture.repo.top.join(".git");
    let mut state = adlc_core::state::load(&store, &run).unwrap();
    state.open = 1;
    adlc_core::state::save_atomic(&adlc_core::state::run_dir(&store, &run), &state).unwrap();
    fixture.repo.write(
        ".adlc/config.json",
        &json!({"test":{"command":TEST}}).to_string(),
    );
    // The caller holds the review run, so that run allows the command first.
    // The caller is also an ancestor of the holder of the plan run.
    let reply = fixture.engine.handle(&json!({
        "op":"tool-before", "session":"reviewer", "tool":"bash", "args":{"command":TEST}
    }));
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .starts_with(&format!("Run {run}: ")),
        "{reply}"
    );
}

#[test]
fn listed_command_keeps_boundary_checks() {
    for (command, reason) in [
        ("ADLC_NEXT_EVAL=1 node --test", "Eval mode"),
        ("git update-ref refs/adlc/cert/T-x HEAD", "signing"),
        (
            "GIT_DIR=elsewhere git status",
            "Git environment assignments",
        ),
        ("node --test ../outside.js", "`..` path segment"),
        ("node --test .git/config", "frozen .git"),
    ] {
        let reply = with_test("review", command).shell(command, None);
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .to_lowercase()
                .contains(&reason.to_lowercase()),
            "{reply}"
        );
    }
}
