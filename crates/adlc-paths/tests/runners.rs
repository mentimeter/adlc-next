//! Known runners keep their visible paths and working folders in the worktree.

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context() -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec!["".into(), ".git".into(), ".git/adlc-next/**".into()],
        harness_owned: vec![],
    }
}

#[test]
fn runner_denials_name_the_program_and_the_next_action() {
    for (program, command) in [
        ("cargo", "CARGO_TARGET_DIR=/outside/t cargo build"),
        ("cargo", "cargo build --target-dir=/outside/t"),
        ("cargo", "cargo run -- ../x"),
        ("pnpm", "pnpm run gen -- --out ../x"),
        ("yarn", "yarn test --out:../x"),
        ("go", "go test -coverprofile=/outside/c ./..."),
        ("pytest", "pytest --junitxml=/outside/r.xml"),
    ] {
        let decision = decide(&context(), "bash", &json!({"command": command}));
        let Decision::Deny { reason, next } = decision else {
            panic!("allowed {command}");
        };
        assert!(reason.starts_with(&format!("`{program}` ")), "{reason}");
        assert!(
            reason.contains("step `build` may write only inside the worktree"),
            "{reason}"
        );
        assert_eq!(
            next,
            "Keep the runner's paths and folder inside the worktree, such as `--target-dir target/other`."
        );
    }
}

#[test]
fn runner_workdirs_are_checked_in_narrow_and_frozen_steps() {
    let mut ctx = context();
    for narrow in [false, true] {
        if narrow {
            ctx.may_write = vec!["src/**".into()];
        }
        for workdir in ["/outside", "../outside", "~/work", "$HOME"] {
            let decision = decide(
                &ctx,
                "bash",
                &json!({"command": "cargo build", "workdir": workdir}),
            );
            assert!(
                matches!(decision, Decision::Deny { .. }),
                "{workdir}: {decision:?}"
            );
        }
        for command in [
            "cd /outside && cargo build",
            "cd /outside; cargo build",
            "cd /outside || cargo build",
        ] {
            let decision = decide(&ctx, "bash", &json!({"command": command}));
            assert!(
                matches!(decision, Decision::Deny { .. }),
                "{command}: {decision:?}"
            );
        }
    }
}
