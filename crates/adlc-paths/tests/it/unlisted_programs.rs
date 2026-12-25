//! Plain calls to unlisted programs get the broad-step scan in every step, instead of a
//! flat denial. A step whose `mayWrite` matches every path is broad: it runs any line that
//! passes the scan.

use adlc_paths::decide::{Decision, Listed, ListedWord, StepContext, decide, decide_with};
use serde_json::json;

const STEPS: [&str; 11] = [
    "plan",
    "questions",
    "plan-approval",
    "test-first",
    "base-proof",
    "build",
    "static-checks",
    "mutation",
    "review",
    "second-opinion",
    "pull-request",
];

const BROAD_NEXT: [&str; 3] = [
    "Run cp or mv on its own line, without a wrapper, so the core can check the links it copies.",
    "Write the path out without `$'…'` escapes.",
    "Run the commands separately, or without bash -c.",
];

fn protected(step: &str) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: step.into(),
        may_write: vec!["**".into()],
        protected: vec!["tests/fee_test.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn narrow(step: &str) -> StepContext {
    StepContext {
        may_write: vec!["tests/**".into()],
        protected: vec![],
        ..protected(step)
    }
}

fn protected_build() -> StepContext {
    protected("build")
}

fn narrow_test_first() -> StepContext {
    narrow("test-first")
}

fn run(ctx: &StepContext, command: &str) -> Decision {
    decide(ctx, "bash", &json!({"command": command}))
}

fn denial(ctx: &StepContext, command: &str) -> (String, String) {
    match run(ctx, command) {
        Decision::Deny { reason, next } => (reason, next),
        Decision::Allow | Decision::AllowWithWarning { .. } => {
            panic!("allowed {command} in step {}", ctx.step)
        }
    }
}

#[test]
fn plain_unlisted_programs_run_in_every_step() {
    for step in STEPS {
        for ctx in [narrow(step), protected(step)] {
            for command in [
                "node scripts/gen.mjs",
                "make test",
                "./scripts/check.sh --fast",
                "slot.sh cargo test -p demo",
                "jq . package.json",
                "bash scripts/check.sh",
                "FOO=1 make test",
                "node scripts/gen.mjs 2>&1 | tail -20",
                "make gen && cargo test",
            ] {
                assert_eq!(
                    run(&ctx, command),
                    Decision::Allow,
                    "{command} in step {step} with mayWrite {:?}",
                    ctx.may_write
                );
            }
        }
    }
}

#[test]
fn wrappers_inline_code_and_shell_words_stay_unknown_in_a_narrow_step() {
    for command in [
        "timeout 60 make test",
        "xargs make",
        "time make test",
        "node -e 'require(\"child_process\")'",
        // A proven awk program is a read form; this one has a `>` inside its action.
        "awk '{print $1 > \"out\"}' x",
        ". ./env.sh",
        "export A=1",
        "for f in a; do make $f; done",
        "$TOOL x",
    ] {
        let (reason, _) = denial(&narrow_test_first(), command);
        assert!(reason.contains("may write only"), "{command}: {reason}");
        assert_eq!(
            run(&protected_build(), command),
            Decision::Allow,
            "{command}"
        );
    }
    // Code from standard input meets the signing check first, in every step.
    let (reason, _) = denial(&protected_build(), "echo make | sh");
    assert_eq!(reason, "Cannot read code supplied to this command.");
}

#[test]
fn listed_programs_keep_their_rules_in_a_narrow_step() {
    for command in [
        "git stash",
        "git commit -am x",
        "cargo publish",
        "find . -delete",
    ] {
        denial(&narrow_test_first(), command);
    }
    for ctx in [narrow_test_first(), protected_build()] {
        denial(&ctx, "gh pr merge 7");
    }
}

#[test]
fn known_writes_beside_an_unlisted_program_are_still_checked() {
    let (reason, _) = denial(&protected_build(), "node gen.mjs > tests/fee_test.rs");
    assert!(
        reason.contains("tests/fee_test.rs") && reason.contains("protected"),
        "{reason}"
    );
    for command in ["node gen.mjs > src/lib.rs", "make gen && touch src/a.rs"] {
        let (reason, _) = denial(&narrow_test_first(), command);
        assert!(reason.contains("may write only"), "{command}: {reason}");
    }
    assert_eq!(
        run(&narrow_test_first(), "node gen.mjs > tests/out.txt"),
        Decision::Allow
    );
}

#[test]
fn the_broad_scan_applies_to_unlisted_programs() {
    for ctx in [protected_build(), narrow_test_first()] {
        for command in [
            "python3 tools/gen.py --out ../notes.txt",
            "node ~/tool.js",
            "node $HOME/tool.js",
            "node /outside/tool.js",
        ] {
            assert_eq!(
                run(&ctx, command),
                Decision::Allow,
                "{command} in {}",
                ctx.step
            );
        }
        let (reason, next) = denial(&ctx, "node tool.js .git/config");
        assert!(reason.contains("`.git` folder"), "{}: {reason}", ctx.step);
        assert!(BROAD_NEXT.contains(&next.as_str()), "{}: {next}", ctx.step);
        let decision = decide(
            &ctx,
            "bash",
            &json!({"command": "make test", "workdir": "/outside"}),
        );
        assert_eq!(decision, Decision::Allow, "{}", ctx.step);
    }
    // A link can lead into `.git`, so the broad scan names it. In a narrow step the link is
    // a known write, and the step's write list applies to it first.
    let (reason, _) = denial(&protected_build(), "make && ln -s ../x y");
    assert!(reason.contains("link command"), "{reason}");
    let (reason, _) = denial(&narrow_test_first(), "make && ln -s ../x y");
    assert!(
        reason.contains("may write only tests/**; `y` is outside it"),
        "{reason}"
    );
}

#[test]
fn runner_words_beside_an_unlisted_program_keep_the_runner_checks() {
    let (reason, next) = denial(&narrow_test_first(), "make gen && cargo run -- .git/x");
    assert!(reason.starts_with("`cargo` "), "{reason}");
    assert_eq!(
        next,
        "Keep the runner's paths and folder out of `.git`, such as `--target-dir target/other`."
    );
}

#[test]
fn a_first_program_named_by_its_path_outside_the_worktree_runs() {
    for ctx in [protected_build(), narrow_test_first()] {
        for command in [
            "~/tools/slot.sh cargo test -p demo",
            "/opt/tools/run-checks --fast",
            "~/tools/slot.sh cargo test -p demo 2>&1 | tail -20",
            "~/tools/slot.sh --out ../notes.txt",
        ] {
            assert_eq!(
                run(&ctx, command),
                Decision::Allow,
                "{command} in {}",
                ctx.step
            );
        }
    }
    for command in [
        "/usr/bin/git stash",
        "~/bin/env make test",
        "$HOME/tools/slot.sh cargo test",
        "\"$TOOLS\"/slot.sh cargo test",
    ] {
        denial(&narrow_test_first(), command);
    }
    let (reason, _) = denial(&protected_build(), "~/tools/slot.sh > tests/fee_test.rs");
    assert!(reason.contains("protected"), "{reason}");
    assert_eq!(
        run(&protected("review"), "~/tools/slot.sh cargo test"),
        Decision::Allow
    );
}

#[test]
fn an_active_cargo_wrapper_keeps_cargo_out_of_unlisted_programs() {
    let listed = [Listed {
        words: vec![
            ListedWord::Fixed("/work/wrap".into()),
            ListedWord::Cargo,
            ListedWord::Fixed("test".into()),
        ],
        assignments: 0,
        runner_prefix: 1,
        requires_wrapper: true,
    }];
    for ctx in [protected_build(), narrow_test_first()] {
        let run = |command: &str| decide_with(&ctx, &listed, "bash", &json!({"command": command}));
        for command in [
            "slot.sh cargo test -p demo",
            "./other-wrapper /opt/rust/bin/cargo test",
            "make test && slot.sh cargo.exe test",
        ] {
            assert!(
                matches!(run(command), Decision::Deny { .. }),
                "{command} in {}",
                ctx.step
            );
        }
        assert_eq!(
            run("make test"),
            Decision::Allow,
            "make test in {}",
            ctx.step
        );
    }
}
