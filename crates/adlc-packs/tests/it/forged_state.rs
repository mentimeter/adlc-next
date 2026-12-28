use crate::support;

use adlc_evidence::{Predicate, Signer, Statement, StepResult, Subject, Tool};
use adlc_packs::{
    changes,
    steps::{self, Ctx, Verdict},
    test_record,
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
                "staticChecks":{"rust/check":"git --version"}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(top.join(".git/red-a"), "red").unwrap();
        std::fs::write(top.join(".git/red-b"), "green").unwrap();
        std::fs::create_dir_all(top.join("tests")).unwrap();
        std::fs::write(top.join("tests/new.rs"), "// frozen test\n").unwrap();
        test_record::accept_planner_ticket(&top, RUN, &state).unwrap();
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
            folder: RUN,
            run_dir: &self.state,
            deadline: Instant::now() + steps::STEP_BUDGET,
            tests_required: true,
            config_only_no_test: false,
            frozen_base: Some(self.base.clone()),
            frozen_at: last("test-first")
                .map(|statement| statement.subject[0].digest.git_commit.clone()),
            built_tree: last("build").map(|statement| statement.subject[0].digest.git_tree.clone()),
            retroactive: None,
            verification: Vec::new(),
            reuse: None,
            later_review: false,
            round_base: None,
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
                    build: None,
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
    let files: Vec<_> = test_record::freeze(&s.top, &paths)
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
fn without_test_first_a_worktree_config_edit_changes_nothing() {
    let s = Scenario::new();
    let path = s.top.join(format!(".adlc/changes/{RUN}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["tests"] = json!({"required":false,"skipReason":"Synthetic check-only change"});
    std::fs::write(path, ticket.to_string()).unwrap();
    test_record::accept_planner_ticket(&s.top, RUN, &s.state).unwrap();
    let mut ctx = s.ctx();
    ctx.tests_required = false;
    assert_eq!(steps::prepare_without_test_first(&ctx), Verdict::Pass);
    std::fs::write(
        s.top.join(".adlc/config.json"),
        json!({"test":{"command":"git --version"}}).to_string(),
    )
    .unwrap();
    // A config edit in the worktree changes nothing: the run reads the config from commits.
    support::refusal(
        steps::build(&ctx),
        "git diff --no-index --quiet -- .git/red-a .git/red-b",
    );
}
