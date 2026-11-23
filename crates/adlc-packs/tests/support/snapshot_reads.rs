use crate::{
    changes, freeze, manifest,
    steps::{self, Ctx, Verdict},
};
use adlc_conformance::fixture::Scratch;
use serde_json::{Value, json};
use std::{path::PathBuf, process::Command, time::Instant};

const RUN: &str = "T-00000000000000000000000000";

struct Scenario {
    scratch: Scratch,
    state: PathBuf,
}

impl Scenario {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let scratch = Scratch::new(&root.join("target/tmp"), "snapshot-reads").unwrap();
        let top = &scratch.path;
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::write(top.join("src/sample.ts"), "export const value = 0;\n").unwrap();
        for args in [
            vec!["init", "--quiet", "--initial-branch=master"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "fixture",
            ],
        ] {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(top)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let state = top.join(".git/run");
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(top, &state).unwrap();
        let dir = top.join(".adlc/changes").join(RUN);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(RUN);
        ticket["tests"] =
            json!({"required":false,"skipReason":"This synthetic change needs no tests."});
        std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(dir.join("spec.md"), "# Change\n\n## Intent\nCheck the change.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\nCheck 2: `git --version`\n").unwrap();
        let mut overrides = serde_json::Map::new();
        for pack in manifest::builtin().unwrap() {
            for check in &pack.static_checks {
                if check.lint.is_none() {
                    overrides.insert(format!("{}/{}", pack.id, check.id), json!("git --version"));
                }
            }
        }
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({
                "test":{"command":"git --version"},"staticChecks":overrides
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(top.join("src/sample.ts"), "export const value = 1;\n").unwrap();
        let scenario = Self { scratch, state };
        freeze::accept_planner_ticket(&scenario.scratch.path, RUN, &scenario.state).unwrap();
        assert_eq!(
            steps::prepare_without_test_first(&scenario.ctx()),
            Verdict::Pass
        );
        scenario
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx {
            top: &self.scratch.path,
            run: RUN,
            run_dir: &self.state,
            deadline: Instant::now() + steps::STEP_BUDGET,
            tests_required: false,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            existing_work: None,
        }
    }
}

#[test]
fn static_checks_read_the_snapshot_only_before_and_after_checks() {
    let s = Scenario::new();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let mut ctx = s.ctx();
    ctx.built_tree = Some(
        adlc_evidence::subject(ctx.top, "HEAD", None)
            .unwrap()
            .git_tree,
    );
    changes::SNAPSHOT_READS.set(0);
    assert_eq!(steps::static_checks(&ctx), Verdict::Pass);
    let reads = changes::SNAPSHOT_READS.get();
    assert!(
        reads > 0 && reads <= 2,
        "static checks read the snapshot {reads} times; expected at most 2"
    );
}

#[test]
fn static_checks_reuse_the_fresh_snapshot_after_a_build_refresh() {
    let s = Scenario::new();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    changes::SNAPSHOT_READS.set(0);
    assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
    let reads = changes::SNAPSHOT_READS.get();
    assert!(
        reads > 0 && reads <= 3,
        "refreshed static checks read the snapshot {reads} times; expected at most 3"
    );
}

#[test]
fn build_reads_the_snapshot_only_before_and_after_checks() {
    let s = Scenario::new();
    changes::SNAPSHOT_READS.set(0);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let reads = changes::SNAPSHOT_READS.get();
    assert!(
        reads > 0 && reads <= 2,
        "build read the snapshot {reads} times; expected at most 2"
    );
}
