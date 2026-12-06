//! Git environment assignments must not move the checked worktree.

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context() -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: ["", ".git", ".git/adlc-next", ".git/adlc-next/**"]
            .map(str::to_string)
            .to_vec(),
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn denied(ctx: &StepContext, command: &str) {
    let decision = decide(ctx, "bash", &json!({"command": command}));
    let Decision::Deny { reason, next } = decision else {
        panic!("{command}: {decision:?}");
    };
    assert!(reason.contains("environment"), "{command}: {reason}");
    assert_eq!(
        next, "Run git without GIT_WORK_TREE or GIT_DIR.",
        "{command}"
    );
}

#[test]
fn git_environment_cannot_redirect_a_known_command() {
    let ctx = context();
    for command in [
        "GIT_WORK_TREE=.git/adlc-next git checkout -f evil",
        "GIT_WORK_TREE=.git/adlc-next git restore --source=evil --worktree :/",
        "GIT_WORK_TREE=.git/adlc-next git checkout evil -- runs/r1/state.json",
        "env GIT_WORK_TREE=.git/adlc-next git checkout -f evil",
        "export GIT_WORK_TREE=.git/adlc-next; git checkout -f evil",
        "GIT_WORK_TREE=.git/adlc-next; git checkout -f evil",
        "export GIT_WORK_TREE=.git/adlc-next && git restore -p",
        "GIT_WORK_TREE=.git/adlc-next\ngit rm -r runs",
        "env -i 'GIT_WORK_TREE=.git/adlc-next' git rm -r runs",
        "export 'GIT_WORK_TREE=.git/adlc-next'; git checkout main",
        "command env GIT_DIR=elsewhere git status",
    ] {
        denied(&ctx, command);
    }
}

#[test]
fn every_git_environment_name_is_denied_for_known_git_commands() {
    let ctx = context();
    for name in [
        "GIT_WORK_TREE",
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_CONFIG",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_KEY_0",
        "GIT_CONFIG_VALUE_0",
        "GIT_SYNTHETIC_OPTION",
    ] {
        for git in [
            "git checkout main",
            "git restore src/a.rs",
            "git rm src/a.rs",
            "git status",
            "git diff",
            "git mv src/a.rs src/b.rs",
        ] {
            denied(&ctx, &format!("{name}=elsewhere {git}"));
        }
    }
}

#[test]
fn git_environment_is_denied_even_without_frozen_files() {
    let mut ctx = context();
    ctx.frozen.clear();
    for command in [
        "GIT_WORK_TREE=src git checkout main",
        "env GIT_DIR=elsewhere git restore -p",
        "export GIT_CONFIG_GLOBAL=src/config; git diff",
        "GIT_DIR=elsewhere; git status",
    ] {
        denied(&ctx, command);
    }
}

#[test]
fn a_redirected_checkout_still_denies_with_frozen_tests() {
    let mut ctx = context();
    ctx.frozen
        .extend(["tests/unit/fee_test.rs", "tests/unit", "tests"].map(str::to_string));
    denied(
        &ctx,
        "GIT_WORK_TREE=.git/adlc-next git checkout evil -- runs/r1/state.json",
    );
}

#[test]
fn ordinary_git_and_assignment_text_keep_their_checks() {
    let ctx = context();
    for command in [
        "git checkout main",
        "LANG=C git checkout main",
        "echo GIT_WORK_TREE=.git/adlc-next; git checkout main",
        "GIT_WORK_TREE=elsewhere echo ready; git checkout main",
        "printf '%s' 'GIT_DIR=elsewhere'; git checkout main",
        "export OTHER=elsewhere; echo ready",
        "GIT_WORK_TREE=elsewhere cat src/a.rs",
    ] {
        if command.starts_with("export") {
            // export stays an unknown command in a frozen step.
            assert!(
                matches!(decide(&ctx, "bash", &json!({"command": command})), Decision::Deny { next, .. } if next != "Run git without GIT_WORK_TREE or GIT_DIR.")
            );
        } else {
            assert_eq!(
                decide(&ctx, "bash", &json!({"command": command})),
                Decision::Allow,
                "{command}"
            );
        }
    }
}
