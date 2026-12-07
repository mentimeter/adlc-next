use crate::support;

use adlc_evidence::{Predicate, Signer, Statement, StepResult, Subject, Tool};
use adlc_packs::{
    changes, freeze,
    steps::{self, Ctx, Verdict},
};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Instant};

const RUN: &str = "T-00000000000000000000000000";
struct Scenario {
    top: adlc_conformance::fixture::Scratch,
    state: PathBuf,
    base: String,
}
impl Scenario {
    fn new() -> Self {
        let top = support::scratch("forged-state");
        support::git(&top, &["config", "user.name", "Fixture"]);
        support::git(&top, &["config", "user.email", "fixture@example.invalid"]);
        std::fs::write(top.join("note"), "base").unwrap();
        support::commit(&top);
        let state = top.join(".git/run");
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(&top, &state).unwrap();
        let base = changes::base(&state).unwrap();
        let dir = top.join(format!(".adlc/changes/{RUN}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(RUN);
        std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(dir.join("spec.md"), "# Checks\n\n## Intent\nSynthetic checks.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\nCheck 2: `git --version`\n").unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({
                "test":{"command":"git diff --no-index --quiet -- .git/red-a .git/red-b"},
                "staticChecks":{"rust/clippy":"git --version","rust/format":"git --version"}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(top.join(".git/red-a"), "red").unwrap();
        std::fs::write(top.join(".git/red-b"), "green").unwrap();
        std::fs::create_dir_all(top.join("tests")).unwrap();
        std::fs::write(top.join("tests/new.rs"), "// frozen test\n").unwrap();
        freeze::accept_planner_ticket(&top, RUN, &state).unwrap();
        support::commit(&top);
        Self { top, state, base }
    }
    fn ctx(&self) -> Ctx<'_> {
        let statements: Vec<Statement> = adlc_evidence::read_chain(&self.top, RUN)
            .unwrap()
            .into_iter()
            .map(|(_, bytes)| serde_json::from_slice(&bytes).unwrap())
            .collect();
        let last = |step: &str| {
            statements.iter().rev().find(|statement| {
                statement.predicate.step == step && statement.predicate.result == StepResult::Pass
            })
        };
        Ctx {
            top: &self.top,
            run: RUN,
            run_dir: &self.state,
            deadline: Instant::now() + steps::STEP_BUDGET,
            tests_required: true,
            config_only_no_test: false,
            frozen_base: Some(self.base.clone()),
            frozen_at: last("test-first")
                .map(|statement| statement.subject[0].digest.git_commit.clone()),
            built_tree: last("build").map(|statement| statement.subject[0].digest.git_tree.clone()),
            existing_work: None,
        }
    }
    fn statement(&self, step: &str) {
        let head = support::git(&self.top, &["rev-parse", "HEAD"]);
        let statement = Statement {
            _type: adlc_evidence::STATEMENT_TYPE.into(),
            predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: adlc_evidence::subject(&self.top, &head, None).unwrap(),
            }],
            predicate: Predicate {
                eval: false,
                ticket: RUN.into(),
                step: step.into(),
                result: StepResult::Pass,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: Tool {
                    version: "fixture".into(),
                    policy: None,
                },
                previous: None,
                time: adlc_evidence::timestamp(),
            },
        };
        adlc_evidence::append_local(&self.top, RUN, statement, &Signer::Unsigned).unwrap();
    }
    fn red(&self) {
        assert_eq!(steps::test_first(&self.ctx()), Verdict::Pass);
        self.statement("test-first");
        std::fs::write(self.top.join(".git/red-b"), "red").unwrap();
    }
    fn forge_freeze(&self, drop_test: bool) {
        let mut frozen = freeze::Frozen::load(&self.state).unwrap().unwrap();
        if drop_test {
            frozen.files.retain(|file| file.path != "tests/new.rs");
        } else {
            let replacement = freeze::freeze(&self.top, &["tests/new.rs".into()]).unwrap();
            *frozen
                .files
                .iter_mut()
                .find(|file| file.path == "tests/new.rs")
                .unwrap() = replacement.files[0].clone();
        }
        frozen.save(&self.top, &self.state).unwrap();
    }
}

#[test]
fn matching_forged_frozen_hash_cannot_accept_a_rewritten_test() {
    let s = Scenario::new();
    s.red();
    std::fs::write(s.top.join("tests/new.rs"), "// weakened test\n").unwrap();
    s.forge_freeze(false);
    support::commit(&s.top);
    support::refusal(steps::build(&s.ctx()), "tests/new.rs");
    assert!(!s.state.join("output/build").exists());
}

#[test]
fn forged_base_at_test_first_cannot_hide_a_rewritten_test() {
    let mut s = Scenario::new();
    s.red();
    let frozen_at = s.ctx().frozen_at.unwrap();
    std::fs::write(s.top.join("tests/new.rs"), "// weakened test\n").unwrap();
    s.forge_freeze(false);
    std::fs::write(s.state.join("base"), &frozen_at).unwrap();
    support::commit(&s.top);
    support::refusal(steps::build(&s.ctx()), "base");
    support::refusal(steps::static_checks(&s.ctx()), "base");
    assert!(!s.state.join("output/build").exists());
    s.base = frozen_at;
    support::refusal(steps::build(&s.ctx()), "base must precede");
}

#[test]
fn an_empty_frozen_test_set_is_refused() {
    let s = Scenario::new();
    s.red();
    let base = changes::base(&s.state).unwrap();
    std::fs::remove_file(s.top.join("tests/new.rs")).unwrap();
    support::commit(&s.top);
    s.statement("test-first");
    // The statement's range has only config and ticket changes, not tests.
    assert_ne!(base, s.ctx().frozen_at.unwrap());
    s.forge_freeze(true);
    support::refusal(steps::build(&s.ctx()), "No changed frozen test");
}

#[test]
fn forged_base_outside_test_first_history_is_refused() {
    let mut s = Scenario::new();
    s.red();
    let tree = support::git(&s.top, &["rev-parse", "HEAD^{tree}"]);
    let unrelated = support::git(&s.top, &["commit-tree", &tree, "-m", "Unrelated base"]);
    std::fs::write(s.top.join("tests/new.rs"), "// weakened test\n").unwrap();
    s.forge_freeze(false);
    std::fs::write(s.state.join("base"), &unrelated).unwrap();
    support::commit(&s.top);
    support::refusal(steps::build(&s.ctx()), "base");
    support::refusal(steps::static_checks(&s.ctx()), "base");
    assert!(!s.state.join("output/build").exists());
    s.base = unrelated;
    support::refusal(steps::build(&s.ctx()), "base is not an ancestor");
}

#[test]
fn dropping_a_frozen_test_cannot_accept_its_rewrite() {
    let s = Scenario::new();
    s.red();
    s.forge_freeze(true);
    std::fs::write(s.top.join("tests/new.rs"), "// weakened test\n").unwrap();
    support::commit(&s.top);
    support::refusal(steps::build(&s.ctx()), "tests/new.rs");
    assert!(!s.state.join("output/build").exists());
}

#[test]
fn forged_built_cache_cannot_skip_build_checks_and_rechecks_repeat() {
    let s = Scenario::new();
    s.red();
    std::fs::write(s.top.join(".adlc/changes").join(RUN).join("spec.md"), "# Checks\n\n## Intent\nSynthetic checks.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git config --file .git/check-marker fixture.checked true`\nCheck 2: `git --version`\n").unwrap();
    support::commit(&s.top);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    s.statement("build");
    std::fs::write(s.top.join("note"), "after build").unwrap();
    support::commit(&s.top);
    let paths = changes::changed_files(&s.top, &changes::base(&s.state).unwrap()).unwrap();
    let files: Vec<_> = freeze::freeze(&s.top, &paths)
        .unwrap()
        .files
        .into_iter()
        .map(|file| json!({"path":file.path,"sha256":file.sha256}))
        .collect();
    std::fs::write(
        s.state.join("built.json"),
        json!({"files":files}).to_string(),
    )
    .unwrap();
    for _ in 0..2 {
        std::fs::remove_file(s.top.join(".git/check-marker")).unwrap();
        assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
        assert!(
            s.top.join(".git/check-marker").is_file(),
            "build checks must run on every call until build is certified"
        );
    }
}

#[test]
fn without_test_first_config_freeze_still_relies_on_run_state() {
    let s = Scenario::new();
    let path = s.top.join(format!(".adlc/changes/{RUN}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["tests"] = json!({"required":false,"skipReason":"Synthetic check-only change"});
    std::fs::write(path, ticket.to_string()).unwrap();
    freeze::accept_planner_ticket(&s.top, RUN, &s.state).unwrap();
    let mut ctx = s.ctx();
    ctx.tests_required = false;
    assert_eq!(steps::prepare_without_test_first(&ctx), Verdict::Pass);
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"git --version"}}).to_string(),
    )
    .unwrap();
    let paths = freeze::frozen_paths(&s.state).unwrap();
    freeze::freeze(&s.top, &paths)
        .unwrap()
        .save(&s.top, &s.state)
        .unwrap();
    assert_eq!(steps::build(&ctx), Verdict::Pass);
}

#[test]
fn unsigned_local_statement_ref_can_be_forged_too() {
    let s = Scenario::new();
    s.red();
    std::fs::write(s.top.join("tests/new.rs"), "// weakened test\n").unwrap();
    s.forge_freeze(false);
    support::commit(&s.top);
    // Local chain validation is not authentication. Only the gate decides.
    s.statement("test-first");
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}

#[test]
fn config_absent_at_test_first_cannot_be_added_with_a_forged_freeze() {
    let s = Scenario::new();
    let path = s.top.join(format!(".adlc/changes/{RUN}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["tests"] = json!({"required":false,"skipReason":"Synthetic check-only change"});
    std::fs::write(path, ticket.to_string()).unwrap();
    freeze::accept_planner_ticket(&s.top, RUN, &s.state).unwrap();
    std::fs::remove_file(s.top.join(".adlc/config.json")).unwrap();
    support::commit(&s.top);
    let mut ctx = s.ctx();
    ctx.tests_required = false;
    assert_eq!(steps::test_first(&ctx), Verdict::Pass);
    s.statement("test-first");
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"git --version"}}).to_string(),
    )
    .unwrap();
    let mut paths = freeze::frozen_paths(&s.state).unwrap();
    paths.push(".adlc/config.json".into());
    freeze::freeze(&s.top, &paths)
        .unwrap()
        .save(&s.top, &s.state)
        .unwrap();
    support::commit(&s.top);
    support::refusal(steps::build(&s.ctx()), ".adlc/config.json");
}

#[test]
fn frozen_tests_keep_the_personal_crlf_checkout_exception() {
    let name = "frozen_tests_keep_the_personal_crlf_checkout_exception";
    if std::env::var("ADLC_FROZEN_CRLF").as_deref() != Ok("1") {
        let scratch = support::scratch("frozen-crlf-global");
        let global = scratch.join(".git/global");
        std::fs::write(&global, "[core]\n    autocrlf = true\n").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                format!("forged_state::{name}").as_str(),
                "--nocapture",
            ])
            .env("ADLC_FROZEN_CRLF", "1")
            .env("GIT_CONFIG_GLOBAL", global)
            .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
            "the child ran no test"
        );
        return;
    }
    let s = Scenario::new();
    std::fs::write(s.top.join("tests/new.rs"), "// frozen test\r\n").unwrap();
    s.red();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
}
