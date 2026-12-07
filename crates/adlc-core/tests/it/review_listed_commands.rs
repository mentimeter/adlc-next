use crate::review_support as support;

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
                    confirmed: vec![],
                    evidence: vec![],
                    statement_written: false,
                    owner_reason: None,
                    fix_after_accept: false,
                    not_run_reason: None,
                    resolution_note: None,
                    rounds_limit_from: None,
                    granted_rounds: 0,
                    accepted: false,
                    restart: false,
                    controls: vec![],
                    rule_actions: vec![],
                    review_eval: None,
                },
                Kind::for_step(step),
            )
            .unwrap();
        }
        fixture.repo.write(".adlc/config.json", &config.to_string());
        fixture.freeze(&[".adlc/config.json"]);
        fixture
    }

    fn run_dir(&self) -> std::path::PathBuf {
        self.repo
            .top
            .join(format!(".git/adlc-next/runs/{}", self.run))
    }

    fn freeze(&self, paths: &[&str]) {
        let paths: Vec<_> = paths.iter().map(|path| (*path).into()).collect();
        adlc_packs::freeze::freeze(&self.repo.top, &paths)
            .unwrap()
            .save(&self.repo.top, &self.run_dir())
            .unwrap();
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
        fixture.assert_unknown(&format!("{exact} --workspace"));
        fixture.assert_unknown(&format!("{exact} && true"));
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
            assigned_path.assert_unknown(&format!("PATH=. '{wrapper}' cargo test --offline"));
            assert_eq!(
                assigned_path.shell("PATH=. cargo test --offline", None)["decision"],
                "deny"
            );
        }
        fixture.repo.write(
            ".adlc/config.json",
            r#"{"test":{"command":"cargo test --all"}}"#,
        );
        fixture.assert_unknown(&exact);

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
fn review_lists_only_the_unchanged_scoped_script() {
    let fixture = Fixture::with_base("review", json!({}), |repo| {
        repo.write(
            "package.json",
            r#"{"scripts":{"typecheck:affected":"node check.mjs"}}"#,
        );
        repo.write("bun.lock", "");
        git(&repo.top, &["add", "package.json", "bun.lock"]);
        git(
            &repo.top,
            &["-c", "commit.gpgsign=false", "commit", "-qm", "Add check"],
        );
    });
    fixture.assert_shell("bun run typecheck:affected", "allow");
    fixture.repo.write(
        "package.json",
        r#"{"scripts":{"typecheck:affected":"node other.mjs"}}"#,
    );
    fixture.assert_unknown("bun run typecheck:affected");
}

#[test]
fn review_accepts_one_trailing_newline() {
    let fixture = with_test("review", TEST);
    fixture.assert_shell(&format!("{TEST}\n"), "allow");
    for suffix in ["\n\n", ";\n", "\ntouch x\n"] {
        fixture.assert_unknown(&format!("{TEST}{suffix}"));
    }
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
        "LD_PRELOAD=x NODE_ENV=test node --test",
        "'NODE_ENV=test' node --test",
    ] {
        fixture.assert_unknown(command);
    }
}

#[test]
fn review_denies_extra_args() {
    with_test("review", TEST).assert_unknown(&format!("{TEST} --eval x"));
}

#[test]
fn review_denies_unlisted_node() {
    let fixture = with_test("review", TEST);
    fixture.assert_unknown("node check.js");
    fixture.assert_shell("node -e \"require('fs').writeFileSync('x', '')\"", "deny");
    // Read-only inline code is a read form in every step (contract, "Read-only inline code").
    fixture.assert_shell("node -e 'console.log(1)'", "allow");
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
        fixture.assert_unknown(&format!("{TEST}{suffix}"));
    }
    fixture.repo.write("sub/file", "");
    fixture.assert_unknown(&format!("cd sub && {TEST}"));
}

#[test]
fn review_denies_shell_prefixes_and_nonliteral_spelling() {
    let fixture = with_test("review", TEST);
    for command in [
        format!("exec {TEST}"),
        format!("env {TEST}"),
        format!("{TEST}\r"),
        "node --test $'test/a.test.js'".into(),
    ] {
        fixture.assert_unknown(&command);
    }
}

#[test]
fn review_denies_listed_command_outside_root() {
    let fixture = with_test("review", TEST);
    fixture.repo.write("sub/file", "");
    let reply = fixture.shell(TEST, Some("sub"));
    assert_unknown(TEST, &reply);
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
    fixture.repo.write("@args.ts", "");
    fixture.repo.write("+args.ts", "");
    for path in [".GIT/config", ".git./config"] {
        if !fixture.repo.top.join(path).exists() {
            fixture.repo.write(path, "");
        }
    }
    fixture.assert_shell("node lint.js src/a.ts src/b.ts", "allow");
    for args in [
        "src/a.ts --fix",
        "-fix.ts",
        "@args.ts",
        "+args.ts",
        "/src/a.ts",
        "src/../src/a.ts",
        "../x.js",
        "src/missing.ts",
        "src",
        "src/*.ts",
        ".git/config",
        ".GIT/config",
        ".git./config",
        "",
    ] {
        fixture.assert_unknown(&format!("node lint.js {args}"));
    }
}

#[test]
fn review_static_check_files_excludes_writable_and_frozen_paths() {
    let fixture = Fixture::new(
        "review",
        json!({
            "staticChecks":{"typescript/typecheck":"node lint.js {files}"},
            "harnessOwned":["scratch/**"]
        }),
    );
    let verdict = format!(".adlc/changes/{}/review-verdicts.json", fixture.run);
    for path in [verdict.as_str(), "scratch/data", "src/frozen.ts"] {
        fixture.repo.write(path, "");
    }
    fixture.freeze(&[".adlc/config.json", "src/frozen.ts"]);
    for path in [&verdict, "scratch/data", "src/frozen.ts"] {
        fixture.assert_unknown(&format!("node lint.js {path}"));
    }
}

#[test]
fn review_static_check_files_denies_a_case_alias_of_a_frozen_path() {
    let fixture = Fixture::new(
        "review",
        json!({"staticChecks":{"typescript/typecheck":"node lint.js {files}"}}),
    );
    fixture.repo.write("src/frozen.ts", "");
    if !fixture.repo.top.join("src/FROZEN.ts").is_file() {
        return; // This disk treats the two spellings as different paths.
    }
    fixture.freeze(&[".adlc/config.json", "src/frozen.ts"]);
    fixture.assert_unknown("node lint.js src/FROZEN.ts");
}

#[cfg(unix)]
#[test]
fn review_static_check_files_denies_symlink_escapes() {
    let fixture = Fixture::new(
        "review",
        json!({"staticChecks":{"typescript/typecheck":"node lint.js {files}"}}),
    );
    let outside = Repo::default();
    fixture.assert_unknown(&format!(
        "node lint.js '{}'",
        fixture.repo.top.join("src/a.rs").display()
    ));
    for (name, target) in [
        ("outside.ts", outside.top.join("src/a.rs")),
        ("metadata.ts", fixture.repo.top.join(".git/config")),
    ] {
        std::os::unix::fs::symlink(target, fixture.repo.top.join(name)).unwrap();
        fixture.assert_unknown(&format!("node lint.js {name}"));
    }
}

#[test]
fn review_static_check_expands_each_placeholder() {
    let fixture = Fixture::new(
        "review",
        json!({"staticChecks":{"typescript/typecheck":"n {files} -- {files}"}}),
    );
    fixture.repo.write("src/a.ts", "");
    fixture.repo.write("src/b.ts", "");
    fixture.assert_shell("n src/a.ts -- src/b.ts src/a.ts", "allow");
    for command in ["n -- src/b.ts", "n src/a.ts --"] {
        fixture.assert_unknown(command);
    }
}

#[test]
fn review_lists_only_overridden_lint_commands() {
    let fixture = Fixture::new(
        "review",
        json!({"staticChecks":{"typescript/security-lint":"node lint.js"}}),
    );
    fixture.assert_shell("node lint.js", "allow");
    fixture.assert_unknown("adlc-lint lint.json");
}

#[test]
fn review_test_files_word_is_literal() {
    let fixture = with_test("review", "node --test {files}");
    fixture.assert_shell("node --test '{files}'", "allow");
    fixture.assert_unknown("node --test src/a.rs");
}

#[test]
fn review_unreadable_config_lists_nothing() {
    let fixture = with_test("review", TEST);
    fixture.repo.write(".adlc/config.json", "{");
    fixture.freeze(&[".adlc/config.json"]);
    fixture.assert_unknown(TEST);
}

#[test]
fn review_skips_unsplittable_listed_command() {
    let fixture = Fixture::new(
        "review",
        json!({"test":{"command":TEST,"scopes":[{"paths":["src/**"],"command":"node --test '"}]}}),
    );
    fixture.assert_shell(TEST, "allow");
    fixture.assert_unknown("node --test '");
}

#[test]
fn review_drifted_config_lists_nothing() {
    let fixture = with_test("review", TEST);
    fixture.assert_shell(TEST, "allow");
    let new = "node --test test/b.test.js";
    fixture.repo.write(
        ".adlc/config.json",
        &json!({
            "test":{"command":new,"scopes":[{"paths":["src/**"],"command":TEST}]}
        })
        .to_string(),
    );
    for command in [new, TEST] {
        fixture.assert_unknown(command);
    }
}

#[test]
fn review_config_without_frozen_record_lists_nothing() {
    let fixture = with_test("review", TEST);
    fixture.freeze(&[]);
    fixture.assert_unknown(TEST);
    std::fs::remove_file(fixture.run_dir().join("frozen.json")).unwrap();
    fixture.assert_unknown(TEST);
}

#[test]
fn plan_approval_still_denies_test_command() {
    for step in ["plan-approval", "questions"] {
        with_test(step, TEST).assert_shell(TEST, "deny");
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
    // not (contract 8, "Unlisted programs in build steps").
    with_test("build", TEST).assert_shell(TEST, "allow");
}

#[test]
fn listed_command_needs_every_run() {
    let fixture = with_test("review", TEST);
    fixture.assert_shell(TEST, "allow");
    git(&fixture.repo.top, &["branch", "other"]);
    git(&fixture.repo.top, &["switch", "other"]);
    git(&fixture.repo.top, &["restore", ".adlc/config.json"]);
    let run = start(&fixture.engine, "verifier");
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
