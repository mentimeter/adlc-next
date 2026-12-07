//! A run seen through its sessions: a subagent is governed by the step of
//! the session that holds the run.

use adlc_paths::decide::{
    Decision, GuardedStep, RunLookup, StepContext, TestConfigRepair, decide_for_session,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

/// A stand-in for the core's table of runs.
struct Fake {
    parents: HashMap<String, String>,
    runs: RefCell<HashMap<String, StepContext>>,
}

impl RunLookup for Fake {
    fn runs_for_session(&self, session: &str) -> Result<Vec<(String, StepContext)>, Decision> {
        let chain = adlc_paths::decide::session_chain(session, |session| {
            self.parents.get(session).cloned()
        })?;
        Ok(self
            .runs
            .borrow()
            .iter()
            .filter(|(member, _)| chain.contains(*member))
            .map(|(run, ctx)| (run.clone(), ctx.clone()))
            .collect())
    }
}

impl Fake {
    fn new(parents: &[(&str, &str)]) -> Self {
        Fake {
            parents: parents
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            runs: RefCell::new(HashMap::new()),
        }
    }

    fn set_step(&self, session: &str, ctx: StepContext) {
        self.runs.borrow_mut().insert(session.to_string(), ctx);
    }
}

fn step(name: &str, may_write: &[&str], frozen: &[&str]) -> StepContext {
    let list = |items: &[&str]| items.iter().map(|s| s.to_string()).collect();
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: name.into(),
        may_write: list(may_write),
        frozen: list(frozen),
        harness_owned: vec![".harness/scratch/**".into()],
        scratchpad: None,
    }
}

fn build() -> StepContext {
    step("build", &["src/**", "tests/**"], &["tests/fee_test.rs"])
}

fn write_to(path: &str) -> Value {
    json!({"filePath": path, "content": "x"})
}

fn run() -> Fake {
    let fake = Fake::new(&[("builder", "main"), ("investigator", "builder")]);
    fake.set_step("main", build());
    fake
}

#[test]
fn subagent_write_outside_may_write_is_denied_with_reason_and_next() {
    let fake = run();

    // The builder writes inside the step's mayWrite.
    assert_eq!(
        decide_for_session(&fake, "builder", "write", &write_to("src/lib.rs")),
        Decision::Allow
    );

    // The builder writes outside it.
    match decide_for_session(&fake, "builder", "write", &write_to("docs/notes.md")) {
        Decision::Deny { reason, next } => {
            assert!(reason.contains("docs/notes.md"), "{reason}");
            assert!(reason.contains("src/**"), "{reason}");
            assert!(!next.is_empty());
        }
        Decision::Allow => panic!("the builder wrote outside mayWrite"),
    }

    // A subagent of the subagent is governed by the same run.
    let shell = json!({"command": "echo x > tests/fee_test.rs"});
    match decide_for_session(&fake, "investigator", "bash", &shell) {
        Decision::Deny { reason, next } => {
            assert!(reason.contains("tests/fee_test.rs"), "{reason}");
            assert!(!next.is_empty());
        }
        Decision::Allow => panic!("the investigator wrote a frozen file"),
    }

    // Reading the frozen file is fine.
    assert_eq!(
        decide_for_session(
            &fake,
            "investigator",
            "read",
            &json!({"filePath": "tests/fee_test.rs"})
        ),
        Decision::Allow
    );

    // The session that holds the run is governed too.
    assert!(matches!(
        decide_for_session(&fake, "main", "write", &write_to("docs/notes.md")),
        Decision::Deny { .. }
    ));

    // A session with no run in its chain is not governed.
    assert_eq!(
        decide_for_session(&fake, "stranger", "write", &write_to("docs/notes.md")),
        Decision::Allow
    );

    // The run moves to the plan step; the same write is now denied.
    fake.set_step("main", step("plan", &[".adlc/changes/T-X/**"], &[]));
    match decide_for_session(&fake, "builder", "write", &write_to("src/lib.rs")) {
        Decision::Deny { reason, .. } => {
            assert!(
                reason.contains("plan") && reason.contains("src/lib.rs"),
                "{reason}"
            );
        }
        Decision::Allow => panic!("the plan step may not write src/lib.rs"),
    }
}

#[test]
fn repair_calls_still_require_every_governing_run_to_allow_them() {
    struct Runs(bool, TestConfigRepair);
    impl RunLookup for Runs {
        fn runs_for_session(&self, _: &str) -> Result<Vec<(String, StepContext)>, Decision> {
            unreachable!("the guard uses the per-run repair context")
        }

        fn guarded_runs_for_session(
            &self,
            _: &str,
        ) -> Result<Vec<(String, GuardedStep)>, Decision> {
            let mut runs = vec![(
                "repair".into(),
                GuardedStep {
                    context: step("test-first", &["**/*.test.js"], &[]),
                    test_config_repair: self.1,
                    restore: None,
                    existing_tests: Default::default(),
                },
            )];
            if self.0 {
                runs.push((
                    "approval".into(),
                    GuardedStep {
                        context: step("plan-approval", &[], &[]),
                        test_config_repair: TestConfigRepair::Inactive,
                        restore: None,
                        existing_tests: Default::default(),
                    },
                ));
            }
            Ok(runs)
        }
    }
    let read = json!({"command":"git -C . status --short"});
    let staged_test = json!({"command":"git add -- new.test.js"});
    for repair in [TestConfigRepair::Writable, TestConfigRepair::Blocked] {
        assert_eq!(
            decide_for_session(&Runs(true, repair), "child", "bash", &read),
            Decision::Allow
        );
        assert_eq!(
            decide_for_session(&Runs(false, repair), "child", "bash", &staged_test),
            Decision::Allow
        );
        assert!(matches!(
            decide_for_session(&Runs(true, repair), "child", "bash", &staged_test),
            Decision::Deny { reason, .. } if reason.contains("approval")
        ));
    }
}

#[test]
fn a_member_does_not_hide_a_loop_later_in_its_parent_chain() {
    let fake = Fake::new(&[("member", "ancestor"), ("ancestor", "member")]);
    fake.set_step("member", build());
    assert!(matches!(
        decide_for_session(&fake, "member", "read", &json!({"filePath":"x"})),
        Decision::Deny { reason, .. } if reason == "Cannot find the run of this session: its parent chain loops or exceeds the depth limit."
    ));
}

#[test]
fn a_parent_cycle_is_denied() {
    let fake = Fake::new(&[("a", "b"), ("b", "a")]);
    fake.set_step("elsewhere", build());
    for session in ["a", "b"] {
        match decide_for_session(&fake, session, "read", &json!({"filePath": "x"})) {
            Decision::Deny { reason, next } => {
                assert!(reason.contains("find the run of this session"), "{reason}");
                assert_eq!(
                    next,
                    "Call adlc_next from the session that started the run, or ask the owner to run /adlc-next again."
                );
            }
            Decision::Allow => panic!("a cycle must be denied"),
        }
    }
}

#[test]
fn read_only_step_denials_say_how_to_finish_without_writing() {
    let fake = run();
    fake.set_step("main", step("static-checks", &[], &["tests/fee_test.rs"]));
    for (path, expected_reason, prefix) in [
        ("src/lib.rs", "may write no files", ""),
        (
            "tests/fee_test.rs",
            "is frozen",
            "Leave `tests/fee_test.rs` unchanged; ",
        ),
    ] {
        let Decision::Deny { reason, next } =
            decide_for_session(&fake, "main", "write", &write_to(path))
        else {
            panic!("static-checks wrote {path}");
        };
        assert!(
            reason.contains(path) && reason.contains(expected_reason),
            "{reason}"
        );
        let guidance = if prefix.is_empty() { "This" } else { "this" };
        assert_eq!(
            next,
            format!(
                "{prefix}{guidance} step writes no files; do its work without writing, then call done; call next to reread the step."
            )
        );
    }
}

#[test]
fn a_session_pointing_at_itself_is_denied() {
    let fake = Fake::new(&[("a", "a")]);
    assert!(matches!(
        decide_for_session(&fake, "a", "write", &write_to("src/a.rs")),
        Decision::Deny { .. }
    ));
}

#[test]
fn a_chain_deeper_than_32_is_denied_and_one_of_32_is_followed() {
    // s0 -> s1 -> ... -> s<len>; the last session holds the run.
    let chain = |len: usize| {
        let names: Vec<String> = (0..=len).map(|i| format!("s{i}")).collect();
        let pairs: Vec<(&str, &str)> = (0..len)
            .map(|i| (names[i].as_str(), names[i + 1].as_str()))
            .collect();
        let fake = Fake::new(&pairs);
        fake.set_step(&names[len], build());
        fake
    };
    let shallow = chain(32);
    assert!(matches!(
        decide_for_session(&shallow, "s0", "write", &write_to("docs/a.md")),
        Decision::Deny { reason, .. } if reason.contains("docs/a.md")
    ));
    let deep = chain(33);
    assert!(matches!(
        decide_for_session(&deep, "s0", "write", &write_to("src/a.rs")),
        Decision::Deny { reason, .. } if reason.contains("find the run of this session")
    ));
}

/// A run open in the caller's worktree whose tree does not hold the caller.
struct Outside(StepContext);

impl RunLookup for Outside {
    fn runs_for_session(&self, _session: &str) -> Result<Vec<(String, StepContext)>, Decision> {
        Ok(Vec::new())
    }

    fn outside_runs_for_session(
        &self,
        _session: &str,
    ) -> Result<Vec<(String, GuardedStep)>, Decision> {
        Ok(vec![(
            "T-outside".into(),
            GuardedStep {
                context: self.0.clone(),
                test_config_repair: TestConfigRepair::Inactive,
                existing_tests: Default::default(),
                restore: None,
            },
        )])
    }
}

#[test]
fn a_session_outside_an_open_run_reads_but_cannot_write() {
    let open = Outside(step("build", &["**"], &[]));
    for (tool, args) in [
        ("write", write_to("src/a.rs")),
        ("write", write_to(".harness/scratch/a")),
        (
            "edit",
            json!({"filePath": "docs/a.md", "oldString": "a", "newString": "b"}),
        ),
        ("bash", json!({"command": "echo x > a.txt"})),
        ("bash", json!({"command": "some-tool --fix"})),
    ] {
        match decide_for_session(&open, "stranger", tool, &args) {
            Decision::Deny { reason, next } => {
                assert!(reason.starts_with("Run T-outside is open"), "{reason}");
                assert!(next.contains("another worktree"), "{next}");
            }
            Decision::Allow => panic!("{tool} {args} should be denied"),
        }
    }
    for (tool, args) in [
        ("read", json!({"filePath": "src/a.rs"})),
        ("grep", json!({"pattern": "fee"})),
        ("bash", json!({"command": "git log --oneline"})),
        ("adlc_next", json!({"action": "next"})),
    ] {
        assert_eq!(
            decide_for_session(&open, "stranger", tool, &args),
            Decision::Allow,
            "{tool} {args}"
        );
    }
}

#[test]
fn outside_git_reads_cannot_explicitly_run_helpers() {
    for name in ["build", ""] {
        let open = Outside(step(name, &["**"], &[]));
        for command in [
            "git diff --ext-diff",
            "git diff --ext",
            "git log --textconv",
            "git log --text",
            "git log --show-signature -1",
            "git log --show-sig -1",
            "git log -1 --format='%G?'",
            "git log -1 --format='%+G?'",
            "git log -1 --format='%-G?'",
            "git log -1 --format='% G?'",
            "git show --pretty='format:%GS'",
            "git rev-list --format='%GK' HEAD",
            "git log --format='%%%G?'",
            "git log --format='%+%G?'",
            "git log --format='%- %G?'",
            "git for-each-ref --format='%(signature:grade)' refs/heads",
            "git for-each-ref --format='%(*signature:grade)' refs/tags",
            "git for-each-ref --sort=signature:grade refs/heads",
            "git for-each-ref --sort=-signature:grade refs/heads",
            "git for-each-ref --sort=version:signature:grade refs/heads",
            "git for-each-ref --sort=-v:signature:grade refs/heads",
            "git for-each-ref --sort signature:grade refs/heads",
            "git diff \"$DIFF_OPTION\"",
            "git status --help",
            "git status && git diff --ext-diff",
            "git status && git diff \"$DIFF_OPTION\"",
            "git log --show-signature -1 && git status",
            "timeout 10 git diff --ext-diff",
        ] {
            assert!(
                matches!(
                    decide_for_session(&open, "stranger", "bash", &json!({"command":command})),
                    Decision::Deny { .. }
                ),
                "{name}: {command}"
            );
        }
        for command in [
            "git diff",
            "git log -1",
            "git log -1 --format='%h %s'",
            "git log -1 --format='%%G?'",
            "git log -1 --format='%%+G?'",
            "git log -1 --format='%+%%G?'",
            "git for-each-ref --format='%%(signature:grade)' refs/heads",
            "git for-each-ref --sort=refname refs/heads",
            "git for-each-ref --sort=version:refname refs/heads",
            "git grep '%G?'",
            "git diff -- --ext-diff",
            "git diff -- --show-signature",
        ] {
            assert_eq!(
                decide_for_session(&open, "stranger", "bash", &json!({"command":command})),
                Decision::Allow,
                "{name}: {command}"
            );
        }
    }

    let mut context = step("", &["**"], &[]);
    context.harness = "claude-code".into();
    let open = Outside(context);
    for command in [
        "git log -1 --format='%+G?' && adlc-next next",
        "git log -1 --format='%+%G?' && adlc-next next",
        "git for-each-ref --format='%(signature:grade)' refs/heads && adlc-next next",
        "git for-each-ref --sort=version:signature:grade refs/heads && adlc-next next",
    ] {
        assert!(
            matches!(
                decide_for_session(&open, "stranger", "bash", &json!({"command":command})),
                Decision::Deny { .. }
            ),
            "{command}"
        );
    }
}

#[test]
fn without_an_outside_run_an_unrelated_session_keeps_its_writes() {
    assert_eq!(
        decide_for_session(&run(), "stranger", "write", &write_to("docs/notes.md")),
        Decision::Allow
    );
}
