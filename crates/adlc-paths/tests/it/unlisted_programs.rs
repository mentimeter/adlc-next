//! Plain calls to unlisted programs in `test-first`, `build`, `static-checks`
//! and `mutation` get the broad-step scan instead of a flat denial.

use adlc_paths::decide::{Decision, Listed, ListedWord, StepContext, decide, decide_with};
use serde_json::json;

const BUILD_STEPS: [&str; 4] = ["test-first", "build", "static-checks", "mutation"];

const BROAD_NEXT: [&str; 3] = [
    "Run cp or mv on its own line, without a wrapper, so the core can check the links it copies.",
    "Write the path out without `$'…'` escapes.",
    "Run the commands separately, or without bash -c.",
];

const FLAT_NEXT: &str = "Use write, edit or apply_patch, or a plain command that names its targets, such as `cmd > file`.";

fn frozen(step: &str) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: step.into(),
        may_write: vec!["**".into()],
        frozen: vec!["tests/fee_test.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn narrow(step: &str) -> StepContext {
    StepContext {
        may_write: vec!["tests/**".into()],
        frozen: vec![],
        ..frozen(step)
    }
}

fn frozen_build() -> StepContext {
    frozen("build")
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
        Decision::Allow => panic!("allowed {command} in step {}", ctx.step),
    }
}

#[test]
fn plain_unlisted_programs_run_in_the_four_build_steps() {
    for step in BUILD_STEPS {
        for ctx in [narrow(step), frozen(step)] {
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
fn other_steps_keep_the_flat_denial() {
    for step in [
        "plan",
        "base-proof",
        "review",
        "second-opinion",
        "pull-request",
        "custom",
    ] {
        for ctx in [narrow(step), frozen(step)] {
            let (reason, next) = denial(&ctx, "make test");
            assert!(
                reason.starts_with("Cannot find what this shell command writes (make)"),
                "{step}: {reason}"
            );
            assert_eq!(next, FLAT_NEXT, "{step}");
        }
    }
    for step in ["questions", "plan-approval"] {
        for ctx in [narrow(step), frozen(step)] {
            let (reason, _) = denial(&ctx, "make test");
            assert!(
                reason.contains("allows only listed read-only shell programs"),
                "{step}: {reason}"
            );
        }
    }
}

#[test]
fn wrappers_inline_code_and_shell_words_stay_unknown() {
    for command in [
        "env make test",
        "timeout 60 make test",
        "xargs make",
        "time make test",
        "bash -c 'make test'",
        "python3 -c 'print(1)'",
        "node -e '1'",
        // A proven awk program is a read form; this one has a `>` inside its action.
        "awk '{print $1 > \"out\"}' x",
        "eval \"$SCRIPT\"",
        "source ./env.sh",
        ". ./env.sh",
        "export A=1",
        "for f in a; do make $f; done",
        "make $(cat target)",
        "$TOOL x",
    ] {
        let (reason, _) = denial(&frozen_build(), command);
        assert!(reason.contains("has frozen files"), "{command}: {reason}");
    }
    // Code from standard input meets the signing check first, in every step.
    let (reason, _) = denial(&frozen_build(), "echo make | sh");
    assert_eq!(reason, "Cannot read code supplied to this command.");
}

#[test]
fn listed_programs_keep_their_rules() {
    for command in [
        "git stash",
        "git commit -am x",
        "gh pr merge 7",
        "cargo publish",
        "npm install left-pad",
        "find . -delete",
        "make test && git stash",
    ] {
        denial(&frozen_build(), command);
    }
}

#[test]
fn known_writes_beside_an_unlisted_program_are_still_checked() {
    for command in [
        "node gen.mjs > tests/fee_test.rs",
        "make gen && cp out.txt tests/fee_test.rs",
    ] {
        let (reason, _) = denial(&frozen_build(), command);
        assert!(
            reason.contains("tests/fee_test.rs") && reason.contains("frozen"),
            "{command}: {reason}"
        );
    }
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
    for ctx in [frozen_build(), narrow_test_first()] {
        for command in [
            "python3 tools/gen.py --out ../notes.txt",
            "node ~/tool.js",
            "node $HOME/tool.js",
            "node /outside/tool.js",
            "node tool.js .git/config",
        ] {
            let (reason, next) = denial(&ctx, command);
            assert!(
                reason.contains("Cannot find what this shell command writes"),
                "{command} in {}: {reason}",
                ctx.step
            );
            assert!(
                BROAD_NEXT.contains(&next.as_str()),
                "{command} in {}: {next}",
                ctx.step
            );
        }
        // A link on the same line is a known write: the link check denies it
        // before the scan runs.
        let (reason, _) = denial(&ctx, "make && ln -s ../x y");
        assert!(
            reason.contains("`../x` is outside the repository")
                || reason.contains("may write only tests/**; `y` is outside it"),
            "{}: {reason}",
            ctx.step
        );
        let decision = decide(
            &ctx,
            "bash",
            &json!({"command": "make test", "workdir": "/outside"}),
        );
        assert!(
            matches!(decision, Decision::Deny { .. }),
            "{}: {decision:?}",
            ctx.step
        );
    }
}

#[test]
fn runner_words_beside_an_unlisted_program_keep_the_runner_checks() {
    let (reason, next) = denial(&frozen_build(), "make gen && cargo run -- ../x");
    assert!(reason.starts_with("`cargo` "), "{reason}");
    assert_eq!(
        next,
        "Keep the runner's paths and folder inside the worktree, such as `--target-dir target/other`."
    );
}

#[test]
fn a_first_program_named_by_its_path_outside_the_worktree_runs() {
    for ctx in [frozen_build(), narrow_test_first()] {
        for command in [
            "~/tools/slot.sh cargo test -p demo",
            "/opt/tools/run-checks --fast",
            "~/tools/slot.sh cargo test -p demo 2>&1 | tail -20",
        ] {
            assert_eq!(
                run(&ctx, command),
                Decision::Allow,
                "{command} in {}",
                ctx.step
            );
        }
        for command in [
            "/usr/bin/git stash",
            "~/bin/env make test",
            "$HOME/tools/slot.sh cargo test",
            "~/tools/slot.sh --out ../notes.txt",
            "\"$TOOLS\"/slot.sh cargo test",
        ] {
            denial(&ctx, command);
        }
    }
    let (reason, _) = denial(&frozen_build(), "~/tools/slot.sh > tests/fee_test.rs");
    assert!(reason.contains("frozen"), "{reason}");
    let (reason, _) = denial(&frozen("review"), "~/tools/slot.sh cargo test");
    assert!(
        reason.contains("Cannot find what this shell command writes"),
        "{reason}"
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
    for ctx in [frozen_build(), narrow_test_first()] {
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
