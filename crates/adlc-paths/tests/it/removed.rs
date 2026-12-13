//! Recursive removals must check every path below a folder.

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::{fs, path::Path};

fn context() -> (Scratch, StepContext) {
    let scratch = adlc_conformance::target_scratch!("removed");
    let root = scratch.path.canonicalize().unwrap().join("repo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests/unit")).unwrap();
    fs::write(root.join("src/a.rs"), "").unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: root.to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        protected: vec!["tests/unit/fee_test.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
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
        "Remove single files, or a folder that holds no protected files, such as `rm -r src/tmp`."
    );
}

#[test]
fn recursive_forms_check_protected_descendants() {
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
    ctx.protected = vec!["src/a.rs/child".into()];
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
    std::os::unix::fs::symlink("../src", Path::new(&ctx.root).join("tests/open")).unwrap();
    ctx.protected = vec!["tests/unit/fee_test.rs".into()];
    assert_eq!(
        decide(&ctx, "bash", &json!({"command": "rm -rf tests/open"})),
        Decision::Allow
    );
    // The plain check still sees the folder behind the link, which holds a protected file.
    let decision = decide(&ctx, "bash", &json!({"command": "rm -rf tests/link"}));
    assert!(
        matches!(&decision, Decision::Deny { reason, .. } if reason.contains("`tests/unit` holds protected") && !reason.contains("recursive removal")),
        "{decision:?}"
    );
}

#[test]
fn earlier_command_makes_a_missing_operand_a_possible_folder() {
    let (_scratch, ctx) = context();
    removed_denied(&ctx, "echo ready && rm -r tests/missing/..");
    let mut ctx = ctx;
    ctx.protected = vec!["src/missing/child".into()];
    // Alone, the missing operand gets the plain check. Its literal folder
    // above a protected path still counts as protected.
    assert!(
        matches!(decide(&ctx, "bash", &json!({"command": "rm -r src/missing"})), Decision::Deny { reason, .. } if reason.contains("`src/missing` holds protected") && !reason.contains("recursive removal"))
    );
    ctx.protected = vec!["src/other/child".into()];
    assert_eq!(
        decide(&ctx, "bash", &json!({"command": "rm -r src/missing"})),
        Decision::Allow
    );
    ctx.protected = vec!["src/missing/child".into()];
    assert!(
        matches!(decide(&ctx, "bash", &json!({"command": "echo ready && rm -r src/missing"})), Decision::Deny { reason, .. } if reason.contains("recursive removal"))
    );
}

#[test]
fn nonrecursive_options_and_rmdir_keep_plain_checks() {
    let (_scratch, ctx) = context();
    for command in ["rm -d src", "rm -f src", "rmdir src", "rm -- -r"] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
    // The plain check treats a folder that holds a protected file as protected.
    for command in ["rm -d tests", "rm -f tests", "rmdir tests"] {
        let decision = decide(&ctx, "bash", &json!({"command": command}));
        assert!(
            matches!(&decision, Decision::Deny { reason, .. } if reason.contains("`tests` holds protected") && !reason.contains("recursive removal")),
            "{command}: {decision:?}"
        );
    }
}

#[test]
fn recursive_removal_requires_coverage_below_the_folder() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["src/*".into()];
    ctx.protected.clear();
    fs::create_dir_all(Path::new(&ctx.root).join("src/gen")).unwrap();
    assert!(
        matches!(decide(&ctx, "bash", &json!({"command": "rm -r src/gen"})), Decision::Deny { reason, next } if reason.contains("recursive removal") && next.starts_with("Remove single files"))
    );
}

#[test]
fn unreadable_git_removal_options_stay_unknown_in_a_narrow_step() {
    let (_scratch, mut ctx) = context();
    ctx.may_write = vec!["src/**".into()];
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
