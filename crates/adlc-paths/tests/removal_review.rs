//! Review cases use the frozen ancestors supplied by a real run.

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::{fs, path::Path};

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
    }
}

fn freeze_test(ctx: &mut StepContext) {
    ctx.frozen
        .extend(["tests/unit/fee_test.rs", "tests/unit", "tests"].map(str::to_string));
}

#[test]
fn parent_segments_after_a_glob_check_the_whole_worktree() {
    let mut ctx = context();
    freeze_test(&mut ctx);
    for command in [
        "git restore 'src/*/../../tests/*'",
        "git checkout main -- 'src/*/../../tests/*'",
        "git rm 'src/*/../../tests/*'",
    ] {
        let decision = decide(&ctx, "bash", &json!({"command": command}));
        assert!(
            matches!(decision, Decision::Deny { reason, next } if reason.contains("the whole worktree") && !reason.contains("``") && !next.is_empty()),
            "{command}"
        );
    }
}

#[test]
fn worktree_restores_ignore_only_frozen_metadata_and_redundant_ancestors() {
    let mut ctx = context();
    for command in [
        "git checkout main",
        "git checkout -b feature origin/main",
        "git restore -p",
        "git checkout -f",
        "git checkout",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
    freeze_test(&mut ctx);
    for command in ["git checkout main", "git restore -p", "git checkout -f"] {
        assert!(
            matches!(decide(&ctx, "bash", &json!({"command": command})), Decision::Deny { reason, .. } if reason.contains("tests/unit/fee_test.rs") && !reason.contains("``")),
            "{command}"
        );
    }
}

#[test]
fn removals_keep_unrelated_folders_writable_with_real_frozen_lists() {
    let mut ctx = context();
    freeze_test(&mut ctx);
    for command in ["rm -r src/tmp", "git rm -r src/tmp"] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
    for command in ["rm -r tests", "rm -r .git", "git rm -r .git", "rm -r ."] {
        assert!(
            matches!(
                decide(&ctx, "bash", &json!({"command": command})),
                Decision::Deny { .. }
            ),
            "{command}"
        );
    }
}

#[test]
fn restore_named_metadata_targets_keep_the_plain_frozen_check() {
    let ctx = context();
    for command in [
        "git restore .git",
        "git checkout main -- .git",
        "git restore .git/adlc-next/run",
    ] {
        assert!(
            matches!(decide(&ctx, "bash", &json!({"command": command})), Decision::Deny { reason, .. } if reason.contains("is frozen")),
            "{command}"
        );
    }
}

#[test]
fn a_root_only_freeze_has_a_readable_restore_denial() {
    let mut ctx = context();
    ctx.frozen = vec!["".into()];
    assert!(
        matches!(decide(&ctx, "bash", &json!({"command": "git checkout main"})), Decision::Deny { reason, .. } if reason.contains("the whole worktree") && !reason.contains("``"))
    );
}

#[test]
fn git_recursive_parent_operands_do_not_depend_on_disk_prefixes() {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "removal-review").unwrap();
    let mut ctx = context();
    ctx.root = scratch
        .path
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .into();
    fs::create_dir_all(Path::new(&ctx.root).join("src/gen")).unwrap();
    fs::write(Path::new(&ctx.root).join("src/a.rs"), "").unwrap();
    fs::write(Path::new(&ctx.root).join("src/gen/g.rs"), "").unwrap();
    ctx.may_write = vec!["src/*".into()];
    ctx.frozen.clear();
    for path in ["nope/../src/gen", "src/a.rs/../gen", "src/gen"] {
        let command = format!("git rm -r {path}");
        let decision = decide(&ctx, "bash", &json!({"command": command}));
        assert!(
            matches!(decision, Decision::Deny { reason, .. } if reason.contains("recursive removal")),
            "{command}"
        );
    }
    for path in ["nope/../src/gen", "src/a.rs/../gen"] {
        let command = format!("rm -r {path}");
        let decision = decide(&ctx, "bash", &json!({"command": command}));
        if cfg!(windows) {
            // Windows folds .. before checking missing or file prefixes.
            assert!(
                matches!(decision, Decision::Deny { reason, .. } if reason.contains("recursive removal")),
                "{command}"
            );
        } else {
            assert_eq!(decision, Decision::Allow, "{command}");
        }
    }
}

#[test]
fn git_rm_accepts_negated_long_flags_but_not_pathspec_files() {
    let mut ctx = context();
    ctx.may_write = vec!["src/**".into()];
    ctx.frozen = vec!["tests/**".into()];
    for option in [
        "--no-cached",
        "--no-force",
        "--no-quiet",
        "--no-dry-run",
        "--no-ignore-unmatch",
        "--no-sparse",
        "--no-pathspec-file-nul",
        "--no-cach",
        "--no-for",
    ] {
        let command = format!("git rm {option} src/a.rs");
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
    for option in [
        "--pathspec-from-file=l",
        "--no-pathspec-from-file",
        "--no-pathspec-from",
    ] {
        let command = format!("git rm {option} src/a.rs");
        assert!(
            matches!(decide(&ctx, "bash", &json!({"command": command})), Decision::Deny { reason, .. } if reason.contains("Cannot find")),
            "{command}"
        );
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_removal_operand_does_not_claim_to_be_a_link_command() {
    let scratch =
        Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "unreadable-removal").unwrap();
    let mut ctx = context();
    ctx.root = scratch
        .path
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .into();
    fs::create_dir_all(Path::new(&ctx.root).join("src")).unwrap();
    std::os::unix::fs::symlink("loop", Path::new(&ctx.root).join("src/loop")).unwrap();
    let decision = decide(&ctx, "bash", &json!({"command": "rm -r src/loop/entry"}));
    assert!(
        matches!(decision, Decision::Deny { reason, next } if reason.contains("src/loop/entry") && !reason.contains("link command") && !next.is_empty())
    );
}
