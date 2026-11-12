//! Restores can bring back committed links that are not on disk yet.

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::{fs, path::Path};

fn context() -> (Scratch, StepContext) {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "restored").unwrap();
    let root = scratch.path.canonicalize().unwrap().join("repo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: root.to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["src/**".into()],
        frozen: vec!["tests/**".into()],
        harness_owned: vec![],
    };
    (scratch, ctx)
}

fn restored_denied(ctx: &StepContext, command: &str) {
    let decision = decide(ctx, "bash", &json!({"command": command}));
    let Decision::Deny { reason, next } = decision else {
        panic!("{command}: {decision:?}");
    };
    assert!(
        reason.contains("may bring back as a link"),
        "{command}: {reason}"
    );
    assert_eq!(
        next,
        "Run the commands separately: restore or check out in one command, then write in the next, so the core can follow any link it brings back."
    );
}

#[test]
fn restore_own_operands_are_exempt_but_redirects_are_not() {
    let (_scratch, ctx) = context();
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command": "git restore src/t src/t/a.rs"})
        ),
        Decision::Allow
    );
    restored_denied(&ctx, "git restore src/t > src/t/log");
}

#[test]
fn moving_or_copying_a_restored_places_parent_is_denied() {
    let (_scratch, ctx) = context();
    for transfer in ["mv", "cp -r", "git mv"] {
        restored_denied(
            &ctx,
            &format!("git restore src/t && {transfer} src src/other"),
        );
    }
}

#[test]
fn restored_places_keep_their_working_folder() {
    let (_scratch, ctx) = context();
    restored_denied(&ctx, "cd src && git restore t && echo x > t/f.rs");
    restored_denied(&ctx, "git restore src/t && cd src && echo x > t/f.rs");
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command": "cd src && git restore t && echo x > other/f.rs"})
        ),
        Decision::Allow
    );
}

#[test]
fn branch_switches_and_magic_cover_the_whole_worktree_even_after_cd() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["**".into()];
    for checkout in [
        "git checkout main",
        "git checkout -b x",
        "git checkout -B x",
        "git checkout --orphan x",
        "git checkout --detach R",
        "git restore ':top:src/a.rs'",
    ] {
        restored_denied(
            &ctx,
            &format!("cd src && {checkout} && echo x > ../other.rs"),
        );
    }
}

#[test]
fn glob_places_start_before_the_first_glob_segment() {
    let (_scratch, ctx) = context();
    for pathspec in ["src/*", "src/t?/a.rs", "src/[ab]/a.rs"] {
        restored_denied(
            &ctx,
            &format!("git restore '{pathspec}' && echo x > src/other/f.rs"),
        );
    }
}

#[test]
fn restores_check_all_orders_and_separators() {
    let (_scratch, ctx) = context();
    for separator in ["|", "&", ";", "&&", "||", "\n"] {
        restored_denied(
            &ctx,
            &format!("echo x > src/t/f.rs {separator} git restore src/t"),
        );
    }
}

#[test]
fn other_worktree_changing_git_commands_stay_unknown() {
    let (_scratch, ctx) = context();
    for command in [
        "switch",
        "reset",
        "stash",
        "merge",
        "pull",
        "rebase",
        "cherry-pick",
        "revert",
        "am",
        "apply",
    ] {
        assert!(matches!(
            decide(&ctx, "bash", &json!({"command": format!("git {command} main")})),
            Decision::Deny { reason, .. } if reason.contains("Cannot find")
        ));
    }
}
