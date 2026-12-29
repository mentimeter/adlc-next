use crate::review_support as support;

use adlc::{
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
    run: String,
}

impl Fixture {
    fn new(step: &'static str, config: Value) -> Self {
        Self::with_base(step, config, |_| {})
    }

    fn with_committed_config(step: &'static str, config: Value) -> Self {
        let repo = Repo::default();
        repo.write(".adlc/config.json", &config.to_string());
        git(&repo.top, &["add", ".adlc/config.json"]);
        git(
            &repo.top,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Configure tests",
            ],
        );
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
        let run = start(&engine, "reviewer");
        Self { engine, repo, run }
    }

    fn with_base(step: &'static str, config: Value, prepare: impl FnOnce(&Repo)) -> Self {
        let repo = Repo::default();
        prepare(&repo);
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
        let run = start(&engine, "reviewer");
        let fixture = Self { engine, repo, run };
        if matches!(step, "review" | "second-opinion") {
            save_kind(
                &fixture.run_dir(),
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
                    approved_missing_tests: vec![],
                    results: vec![],
                    history: vec![],
                    verdicts: vec![],
                    follow_ups: vec![],
                    unfixed: vec![],
                    last_id: 0,
                    confirmed: vec![],
                    evidence: vec![],
                    statement_written: false,
                    owner_reason: None,
                    fix_after_accept: false,
                    not_run_reason: None,
                    resolution_note: None,
                    rounds_limit_from: None,
                    unreviewed_fix: false,
                    fixed_paths: vec![],
                    granted_rounds: 0,
                    accepted: false,
                    restart: false,
                    controls: vec![],
                    rule_actions: vec![],
                    review_eval: None,
                    autofix: Default::default(),
                    pending_fix: None,
                    pending_revert: None,
                    given_up: vec![],
                    reverted: vec![],
                    restate: false,
                    harness_model: None,
                    pending_decisions: vec![],
                    staged: vec![],
                    design_changes: false,
                    resolution: false,
                    round_scope: None,
                    round_scoped: false,
                    round_items: vec![],
                    round_items_round: None,
                    conflicts: vec![],
                    fix_check: None,
                    fix_passes: 0,
                    final_fix: false,
                    fixes: vec![],
                    fix_review_from: None,
                    reviewer_deadlines: Default::default(),
                    reviewer_fallbacks: Default::default(),
                    active_fallbacks: Default::default(),
                    scoped_reviewers: false,
                },
                Kind::for_step(step),
            )
            .unwrap();
        }
        fixture.repo.write(".adlc/config.json", &config.to_string());
        // The run reads its config from commits.
        git(&fixture.repo.top, &["add", ".adlc/config.json"]);
        git(
            &fixture.repo.top,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Configure tests",
            ],
        );
        fixture
    }

    fn run_dir(&self) -> std::path::PathBuf {
        self.repo
            .top
            .join(format!(".git/adlc-next/runs/{}", self.run))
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

    fn assert_unknown(&self, command: &str) {
        assert_unknown(command, &self.shell(command, None));
    }
}

fn start(engine: &Engine, session: &str) -> String {
    let reply = engine
        .handle(&json!({"op":"start","session":session,"request":"Check a synthetic change"}));
    assert_eq!(reply["ok"], true, "{reply}");
    reply["run"].as_str().unwrap().into()
}

fn assert_unknown(command: &str, reply: &Value) {
    assert_eq!(reply["decision"], "deny", "{command}: {reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .contains("Cannot find what this shell command writes"),
        "{command}: {reply}"
    );
}

fn with_test(step: &'static str, command: &str) -> Fixture {
    Fixture::new(step, json!({"test":{"command":command}}))
}

#[test]
fn review_allows_configured_test_command() {
    with_test("review", TEST).assert_shell(TEST, "allow");
}

#[test]
fn test_first_lists_only_the_configured_cargo_wrapper_command() {
    const NAME: &str = "test_first_lists_only_the_configured_cargo_wrapper_command";
    const SCENARIO: &str = "ADLC_LISTED_COMMAND_SCENARIO";
    if std::env::var(SCENARIO).as_deref() == Ok(NAME) {
        let wrapper = std::env::var(adlc_packs::command::CARGO_TEST_WRAPPER_ENV).unwrap();
        let fixture = Fixture::with_committed_config(
            "test-first",
            json!({"test":{"command":"cargo test --offline"}}),
        );
        let cargo = adlc_ticket::program::Lookup::from_env(&fixture.repo.top)
            .find("cargo test --offline")
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let exact = format!("'{wrapper}' '{cargo}' test --offline");
        fixture.assert_shell(&exact, "allow");
        let direct_absolute = format!("'{cargo}' test --offline");
        for direct in [
            "cargo test --offline",
            "cargo test --offline --workspace",
            "cargo test --offline && true",
            "cargo test --offline | tail -3",
            "RUST_BACKTRACE=1 cargo test --offline",
            "cargo --config alias.t='test' t --offline",
            "cargo fmt --check",
            direct_absolute.as_str(),
        ] {
            let reply = fixture.shell(direct, None);
            assert_eq!(reply["decision"], "deny", "{direct}: {reply}");
            assert!(
                reply["reason"]
                    .as_str()
                    .unwrap()
                    .contains("Direct Cargo commands are blocked"),
                "{direct}: {reply}"
            );
        }
        fixture.assert_shell(&format!("{exact} --workspace"), "deny");
        fixture.assert_shell(&format!("{exact} && true"), "deny");
        assert_eq!(fixture.shell(&exact, Some("src"))["decision"], "deny");

        let absolute = Fixture::with_committed_config(
            "test-first",
            json!({"test":{"command":format!("'{cargo}' test --offline")}}),
        );
        absolute.assert_shell(&exact, "allow");

        let review = Fixture::new("review", json!({"test":{"command":"cargo test --offline"}}));
        review.assert_shell(&exact, "allow");
        assert_eq!(
            review.shell("cargo test --offline", None)["decision"],
            "deny"
        );

        let assigned = Fixture::with_committed_config(
            "test-first",
            json!({"test":{"command":"RUST_BACKTRACE=1 cargo test --offline"}}),
        );
        let assigned_cargo = adlc_ticket::program::Lookup::from_env(&assigned.repo.top)
            .find("RUST_BACKTRACE=1 cargo test --offline")
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assigned.assert_shell(
            &format!("RUST_BACKTRACE=1 '{wrapper}' '{assigned_cargo}' test --offline"),
            "allow",
        );
        assert_eq!(
            assigned.shell("cargo test --offline", None)["decision"],
            "deny"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let assigned_path = Fixture::with_committed_config(
                "test-first",
                json!({"test":{"command":"PATH=. cargo test --offline"}}),
            );
            let fake_cargo = assigned_path.repo.top.join("cargo");
            std::fs::write(&fake_cargo, "#!/bin/sh\nexit 0\n").unwrap();
            let mut permissions = std::fs::metadata(&fake_cargo).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&fake_cargo, permissions).unwrap();
            let resolved = adlc_ticket::program::Lookup::from_env(&assigned_path.repo.top)
                .find("PATH=. cargo test --offline")
                .unwrap()
                .to_string_lossy()
                .into_owned();
            assert_ne!(resolved, fake_cargo.to_string_lossy());
            assigned_path.assert_shell(
                &format!("PATH=. '{wrapper}' '{resolved}' test --offline"),
                "allow",
            );
            assigned_path.assert_shell(&format!("PATH=. '{wrapper}' cargo test --offline"), "deny");
            assert_eq!(
                assigned_path.shell("PATH=. cargo test --offline", None)["decision"],
                "deny"
            );
        }
        fixture.repo.write(
            ".adlc/config.json",
            r#"{"test":{"command":"cargo test --all"}}"#,
        );
        // The listing reads the committed config, so an edit in the worktree changes nothing.
        fixture.assert_shell(&exact, "allow");

        let outside = Fixture::with_committed_config(
            "test-first",
            json!({"test":{"command":"cargo test --target-dir ../outside"}}),
        );
        let command = format!("'{wrapper}' cargo test --target-dir ../outside");
        assert_eq!(outside.shell(&command, None)["decision"], "deny");

        let escaped_config =
            r#"cargo --config 'build.target-dir="build\u002f..\u002f..\u002foutside"' test"#;
        let escaped = Fixture::with_committed_config(
            "test-first",
            json!({"test":{"command":escaped_config}}),
        );
        let cargo = adlc_ticket::program::Lookup::from_env(&escaped.repo.top)
            .find(escaped_config)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let command = format!(
            "'{wrapper}' '{cargo}' --config 'build.target-dir=\"build\\u002f..\\u002f..\\u002foutside\"' test"
        );
        let reply = escaped.shell(&command, None);
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .contains("Cargo --config value with a backslash escape"),
            "{reply}"
        );
        return;
    }
    // scratch: allow; the wrapper path is only quoted in commands and is never created.
    let path = std::env::temp_dir().join(format!("adlc-test-wrapper-{}", std::process::id()));
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            format!("review_listed_commands::{NAME}").as_str(),
            "--nocapture",
        ])
        .env(SCENARIO, NAME)
        .env(adlc_packs::command::CARGO_TEST_WRAPPER_ENV, &path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
}

#[test]
fn invalid_cargo_wrapper_still_denies_direct_review_reruns() {
    const NAME: &str = "invalid_cargo_wrapper_still_denies_direct_review_reruns";
    const SCENARIO: &str = "ADLC_LISTED_COMMAND_SCENARIO";
    if std::env::var(SCENARIO).as_deref() == Ok(NAME) {
        let fixture = Fixture::new("review", json!({"test":{"command":"cargo test --offline"}}));
        let reply = fixture.shell("cargo test --offline", None);
        assert_eq!(reply["decision"], "deny", "{reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .contains("Direct Cargo commands are blocked"),
            "{reply}"
        );
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            format!("review_listed_commands::{NAME}").as_str(),
            "--nocapture",
        ])
        .env(SCENARIO, NAME)
        .env(
            adlc_packs::command::CARGO_TEST_WRAPPER_ENV,
            "relative-wrapper",
        )
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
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
fn planning_steps_run_the_test_command() {
    for step in ["plan-approval", "questions"] {
        with_test(step, TEST).assert_shell(TEST, "allow");
    }
}

#[test]
fn narrow_build_still_denies_configured_test_command() {
    // The review listing does not reach build steps: a configured command that a
    // build step cannot read stays unknown there, although review lists it.
    let wrapped = format!("nice {TEST}");
    with_test("review", &wrapped).assert_shell(&wrapped, "allow");
    with_test("build", &wrapped).assert_unknown(&wrapped);
    // A plain call to an unlisted program passes in build steps, configured or
    // not (contract 8, "Unlisted programs").
    with_test("build", TEST).assert_shell(TEST, "allow");
}

#[test]
fn review_steps_enforce_answer_only_writes_and_keep_the_boundary_checks() {
    let fixture = with_test("review", TEST);
    fixture.repo.write("sub/file", "");
    for command in [
        "node check.js",
        "node --test test/a.test.js --eval x",
        "node --test ../outside.js",
        "bun run typecheck:affected",
    ] {
        fixture.assert_shell(command, "allow");
    }
    // Writing outside the verifier's answer file or running unknown forms is denied before it happens.
    for command in [
        "node --test test/a.test.js && touch x",
        "cd sub && node --test",
        "echo x > src/a.rs",
        "cargo fmt",
    ] {
        fixture.assert_shell(command, "deny");
    }
    // The fixer phase keeps its broad write scope while preserving boundary checks.
    let mut state = adlc_review::state::load(&fixture.run_dir())
        .unwrap()
        .unwrap();
    state.phase = Phase::Fixing;
    state.may_write = vec!["**".into()];
    save_kind(&fixture.run_dir(), &state, Kind::Review).unwrap();
    for command in [
        "node check.js",
        "node --test test/a.test.js --eval x",
        "node --test test/a.test.js && touch x",
        "cd sub && node --test",
        "node --test ../outside.js",
        "bun run typecheck:affected",
    ] {
        fixture.assert_shell(command, "allow");
    }
    let eval = ["ADLC_NEXT", "_EVAL=1 node --test"].concat();
    for (command, reason) in [
        (eval.as_str(), "Eval mode"),
        ("git update-ref refs/adlc/cert/T-x HEAD", "signing"),
        (
            "GIT_DIR=elsewhere git status",
            "Git environment assignments",
        ),
        ("echo x > .git/config", ".git"),
    ] {
        let reply = fixture.shell(command, None);
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .to_lowercase()
                .contains(&reason.to_lowercase()),
            "{command}: {reply}"
        );
    }
}
