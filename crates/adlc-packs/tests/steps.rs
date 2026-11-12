mod support;
use adlc_packs::{
    changes,
    steps::{self, Ctx, Verdict},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const RUN: &str = "T-00000000000000000000000000";
struct Scenario {
    top: PathBuf,
    state: PathBuf,
}
impl Scenario {
    fn new(label: &str, required: bool, command: &str) -> Self {
        let top = support::scratch(label);
        support::fixture(&top);
        let state = top.join(".git/adlc-next/runs").join(RUN);
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(&top, &state).unwrap();
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":command}}).to_string(),
        )
        .unwrap();
        let dir = top.join(".adlc/changes").join(RUN);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(RUN);
        ticket["tests"] = json!({"required":required,"skipReason":"Synthetic scenario"});
        std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
        let scenario = Self { top, state };
        scenario.spec("test -f Cargo.toml", "test -f Cargo.lock");
        scenario
    }
    fn ctx(&self) -> Ctx<'_> {
        self.budget(steps::STEP_BUDGET)
    }
    fn budget(&self, budget: Duration) -> Ctx<'_> {
        Ctx {
            top: &self.top,
            run: RUN,
            run_dir: &self.state,
            deadline: Instant::now() + budget,
        }
    }
    fn spec(&self, one: &str, two: &str) {
        std::fs::write(self.top.join(".adlc/changes").join(RUN).join("spec.md"),
            format!("# Checks\n\n## Intent\nVerify the change.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n## Appendix\nCheck 1: `{one}`\nCheck 2: `{two}`\n")).unwrap();
    }
    fn red(&self) {
        std::fs::write(
            self.top.join("tests/new.rs"),
            "#[test]\nfn missing() {\n    panic!(\"missing behaviour\");\n}\n",
        )
        .unwrap();
        assert_eq!(steps::test_first(&self.ctx()), Verdict::Pass);
    }
    #[cfg(unix)]
    fn script(&self, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.top.join("check");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}
fn refusal(verdict: Verdict, text: &str) -> String {
    let Verdict::NotReady { message, next } = verdict else {
        panic!("expected refusal naming {text}");
    };
    assert!(message.contains(text), "{message}");
    assert!(!next.trim().is_empty());
    message
}

#[test]
fn missing_freeze_cannot_disable_build_or_static_checks() {
    let s = Scenario::new("missing-freeze", true, "cargo test --offline");
    s.red();
    std::fs::remove_file(s.state.join("frozen.json")).unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn missing() {}\n").unwrap();
    refusal(steps::build(&s.ctx()), "frozen.json");
    refusal(steps::static_checks(&s.ctx()), "frozen.json");
}

#[test]
fn skip_records_the_config_freeze_and_build_refuses_command_changes() {
    let s = Scenario::new("skip-freeze", false, "cargo test --offline");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let frozen = adlc_packs::freeze::Frozen::load(&s.state)
        .unwrap()
        .expect("skip must save an explicit freeze");
    assert!(
        frozen
            .files
            .iter()
            .any(|file| file.path == ".adlc/config.json")
    );
    std::fs::write(
        s.top.join(".adlc/config.json"),
        r#"{"test":{"command":"test -f Cargo.toml"}}"#,
    )
    .unwrap();
    refusal(steps::build(&s.ctx()), "Frozen test or config");
}

#[test]
fn skip_without_config_saves_an_explicit_empty_freeze() {
    let s = Scenario::new("skip-empty", false, "cargo test --offline");
    std::fs::remove_file(s.top.join(".adlc/config.json")).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert!(
        adlc_packs::freeze::Frozen::load(&s.state)
            .unwrap()
            .expect("explicit freeze required")
            .files
            .is_empty()
    );
}

#[test]
fn test_first_refuses_a_test_that_rewrites_itself_before_panicking() {
    let s = Scenario::new("self-rewrite", true, "cargo test --offline");
    std::fs::write(s.top.join("tests/new.rs"), "#[test]\nfn rewrites_itself() {\n    std::fs::write(\"tests/new.rs\", \"#[test] fn empty() {}\\n\").unwrap();\n    panic!(\"synthetic failure\");\n}\n").unwrap();
    refusal(
        steps::test_first(&s.ctx()),
        "Test files changed while the test command ran",
    );
    assert!(
        !s.state.join("frozen.json").exists(),
        "a refused step cannot save an accepted freeze"
    );
}

#[test]
fn static_checks_retest_code_changed_after_build() {
    let s = Scenario::new("retest", false, "cargo test --offline");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert!(s.state.join("built.json").exists());
    let file = s.top.join("src/lib.rs");
    let broken = std::fs::read_to_string(&file)
        .unwrap()
        .replace("else { 500 }", "else { 7 }");
    std::fs::write(file, broken).unwrap();
    refusal(steps::static_checks(&s.ctx()), "Test command");
}

#[test]
fn static_checks_require_a_saved_build_snapshot() {
    let s = Scenario::new("missing-built", false, "cargo test --offline");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    refusal(steps::static_checks(&s.ctx()), "built.json");
}

#[test]
fn static_checks_retest_code_changed_by_a_static_command() {
    let s = Scenario::new("static-rewrite", false, "cargo test --offline");
    std::fs::write(
        s.top.join("build.rs"),
        r#"fn main() {
    println!("cargo:rerun-if-env-changed=RUSTC_WORKSPACE_WRAPPER");
    if std::env::var("RUSTC_WORKSPACE_WRAPPER")
        .unwrap_or_default()
        .contains("clippy-driver")
    {
        let source = std::fs::read_to_string("src/lib.rs").unwrap();
        std::fs::write("src/lib.rs", source.replace("else { 500 }", "else { 7 }")).unwrap();
    }
}
"#,
    )
    .unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    refusal(steps::static_checks(&s.ctx()), "Test command");
    assert!(
        std::fs::read_to_string(s.top.join("src/lib.rs"))
            .unwrap()
            .contains("else { 7 }")
    );
}

#[test]
fn built_snapshot_includes_deleted_paths() {
    let s = Scenario::new("built-deletion", false, "cargo test --offline");
    std::fs::write(s.top.join("old.txt"), "old synthetic file").unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    std::fs::remove_file(s.top.join("old.txt")).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let built: Value =
        serde_json::from_slice(&std::fs::read(s.state.join("built.json")).unwrap()).unwrap();
    let deleted = built["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "old.txt")
        .unwrap();
    assert!(deleted["sha256"].is_null());
}

#[cfg(unix)]
#[test]
fn build_rechecks_frozen_files_and_freeze_bytes_after_commands() {
    for target in ["test", "record"] {
        let s = Scenario::new(target, false, "./check");
        s.script("exit 0");
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
        // Use an explicit test freeze as well as the skipped config freeze.
        std::fs::write(s.top.join("tests/new.rs"), "synthetic frozen test").unwrap();
        adlc_packs::freeze::freeze(&s.top, &["tests/new.rs".into(), ".adlc/config.json".into()])
            .unwrap()
            .save(&s.state)
            .unwrap();
        let path = if target == "test" {
            "tests/new.rs".into()
        } else {
            format!(".git/adlc-next/runs/{RUN}/frozen.json")
        };
        let content = if target == "test" {
            "changed"
        } else {
            r#"{"files":[]}"#
        };
        s.script(&format!("printf '%s' '{content}' > {path}"));
        refusal(
            steps::build(&s.ctx()),
            if target == "test" {
                "Frozen test or config"
            } else {
                "frozen.json"
            },
        );
    }
}

#[test]
fn a_step_budget_covers_all_commands_and_names_checks_not_run() {
    let s = Scenario::new("budget", false, "test -f Cargo.toml");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    s.spec("sleep 2", "sleep 2");
    let started = Instant::now();
    let message = refusal(steps::build(&s.budget(Duration::from_secs(1))), "Check 1");
    assert!(
        started.elapsed() < Duration::from_millis(2500),
        "the budget must cover the whole step"
    );
    assert!(
        message.contains("Check 2") && message.contains("budget"),
        "{message}"
    );
    assert!(
        !s.state.join("output/build/check-2.log").exists(),
        "the second command must not start after expiry"
    );
}

#[test]
fn test_first_refuses_a_step_level_timeout() {
    let s = Scenario::new("step-timeout", true, "sleep 2");
    std::fs::write(s.top.join("tests/new.rs"), "synthetic changed test").unwrap();
    refusal(
        steps::test_first(&s.budget(Duration::from_millis(100))),
        "TimedOut",
    );
}

#[test]
fn test_first_requires_a_changed_test_file() {
    let s = Scenario::new("no-test-change", true, "cargo test --offline");
    refusal(
        steps::test_first(&s.ctx()),
        "No test file changed since the run started",
    );
    assert!(!s.state.join("output/test-first").exists());
}
