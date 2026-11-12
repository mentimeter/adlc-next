//! Recursive removals must check every path below a folder.

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::{fs, path::Path};

fn context() -> (Scratch, StepContext) {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "removed").unwrap();
    let root = scratch.path.canonicalize().unwrap().join("repo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests/unit")).unwrap();
    fs::write(root.join("src/a.rs"), "").unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: root.to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec!["tests/unit/fee_test.rs".into()],
        harness_owned: vec![],
    };
    (scratch, ctx)
}

fn removed_denied(ctx: &StepContext, command: &str) {
    let decision = decide(ctx, "bash", &json!({"command": command}));
    let Decision::Deny { reason, next } = decision else {
        panic!("{command}: {decision:?}");
    };
    assert!(reason.contains("recursive removal"), "{command}: {reason}");
    assert!(
        reason.contains("tests/unit/fee_test.rs"),
        "{command}: {reason}"
    );
    assert_eq!(
        next,
        "Remove single files, or a folder that holds no frozen files, such as `rm -r src/tmp`."
    );
}

#[test]
fn recursive_forms_check_frozen_descendants() {
    let (_scratch, ctx) = context();
    for command in [
        "rm -r tests",
        "rm -rf tests/unit",
        "rm -fR tests",
        "rm --rec tests",
        "rm --recursive tests",
        "rm tests -r",
        "rm -rf .",
        "cd tests && rm -r unit",
        "git rm -r tests",
        "git rm -r --cached tests",
        "git rm 'tests/*'",
        "git rm -r ':/'",
    ] {
        removed_denied(&ctx, command);
    }
}

#[test]
fn known_file_gets_only_the_plain_check() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["src/a.rs".into()];
    ctx.frozen = vec!["src/a.rs/child".into()];
    assert_eq!(
        decide(&ctx, "bash", &json!({"command": "rm -rf src/a.rs"})),
        Decision::Allow
    );
}

#[cfg(unix)]
#[test]
fn known_link_gets_only_the_plain_check() {
    let (_scratch, mut ctx) = context();
    std::os::unix::fs::symlink("unit", Path::new(&ctx.root).join("tests/link")).unwrap();
    ctx.frozen = vec!["tests/unit/fee_test.rs".into()];
    assert_eq!(
        decide(&ctx, "bash", &json!({"command": "rm -rf tests/link"})),
        Decision::Allow
    );
}

#[test]
fn earlier_command_makes_a_missing_operand_a_possible_folder() {
    let (_scratch, ctx) = context();
    removed_denied(&ctx, "echo ready && rm -r tests/missing/..");
    let mut ctx = ctx;
    ctx.frozen = vec!["src/missing/child".into()];
    assert_eq!(
        decide(&ctx, "bash", &json!({"command": "rm -r src/missing"})),
        Decision::Allow
    );
    assert!(
        matches!(decide(&ctx, "bash", &json!({"command": "echo ready && rm -r src/missing"})), Decision::Deny { reason, .. } if reason.contains("recursive removal"))
    );
}

#[test]
fn nonrecursive_options_and_rmdir_keep_plain_checks() {
    let (_scratch, ctx) = context();
    for command in ["rm -d tests", "rm -f tests", "rmdir tests", "rm -- -r"] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn recursive_removal_requires_coverage_below_the_folder() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["src/*".into()];
    ctx.frozen.clear();
    fs::create_dir_all(Path::new(&ctx.root).join("src/gen")).unwrap();
    assert!(
        matches!(decide(&ctx, "bash", &json!({"command": "rm -r src/gen"})), Decision::Deny { reason, next } if reason.contains("recursive removal") && next.starts_with("Remove single files"))
    );
}

#[test]
fn unreadable_git_removal_options_stay_unknown() {
    let (_scratch, ctx) = context();
    for option in [
        "--pathspec-from-file=l",
        "--pathspec-from=l",
        "--unknown",
        "--pathspec",
    ] {
        assert!(
            matches!(decide(&ctx, "bash", &json!({"command": format!("git rm {option}")})), Decision::Deny { reason, .. } if reason.contains("Cannot find")),
            "{option}"
        );
    }
}
