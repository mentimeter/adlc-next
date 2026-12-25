//! Physical paths are checked without reading file content.
#![cfg(unix)]

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

fn repo() -> Scratch {
    let scratch = adlc_conformance::target_scratch!("resolve");
    for dir in ["real/repo/src", "real/repo/tests", "outside/dir"] {
        fs::create_dir_all(scratch.path.join(dir)).unwrap();
    }
    symlink("real", scratch.path.join("alias")).unwrap();
    scratch
}

fn context(root: &Path) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: root.to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["src/**".into(), "tests/**".into()],
        protected: vec!["tests/fee_test.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn write(root: &Path, path: &str) -> Decision {
    decide(
        &context(root),
        "write",
        &json!({"filePath": path, "content": "x"}),
    )
}

fn denied(decision: Decision) -> String {
    match decision {
        Decision::Deny { reason, next } => {
            assert!(!reason.is_empty() && !next.is_empty());
            reason
        }
        Decision::Allow | Decision::AllowWithWarning { .. } => {
            panic!("symlink write must be denied")
        }
    }
}

#[test]
fn planning_shell_reads_run_from_any_folder() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    symlink(&root, root.join("back")).unwrap();
    symlink(scratch.path.join("outside/dir"), root.join("escape")).unwrap();
    for step in ["questions", "plan-approval"] {
        let mut ctx = context(&root);
        ctx.step = step.into();
        for workdir in [
            root.clone(),
            root.join("back"),
            root.join("src/.."),
            scratch.path.join("alias/repo"),
            root.join("src"),
            root.join("escape/.."),
            root.join("missing"),
        ] {
            assert_eq!(
                decide(
                    &ctx,
                    "bash",
                    &json!({"command":"cat spec.md", "workdir":workdir})
                ),
                Decision::Allow,
                "{}",
                workdir.display()
            );
        }
    }
}

#[test]
fn root_via_symlinked_parent_allows_either_spelling() {
    let scratch = repo();
    let real = fs::canonicalize(scratch.path.join("real/repo")).unwrap();
    let alias = scratch.path.join("alias/repo");
    for (root, target) in [(&real, &alias), (&alias, &real)] {
        let target = target.join("src/new/deep.rs");
        assert!(!target.exists());
        assert_eq!(write(root, target.to_str().unwrap()), Decision::Allow);
    }
}

#[test]
fn symlink_to_outside_may_be_written() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::write(scratch.path.join("outside/x"), "").unwrap();
    symlink("../../../outside/x", root.join("src/out.rs")).unwrap();
    assert_eq!(write(&root, "src/out.rs"), Decision::Allow);
}

#[test]
fn symlink_into_a_git_folder_outside_is_denied() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::create_dir_all(scratch.path.join("outside/other/.git")).unwrap();
    symlink("../../../outside/other/.git", root.join("src/git")).unwrap();
    denied(write(&root, "src/git/config"));
}

#[test]
fn new_file_under_symlinked_dir_outside_may_be_written() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    symlink("../../../outside", root.join("src/out")).unwrap();
    assert_eq!(write(&root, "src/out/new.rs"), Decision::Allow);
}

#[test]
fn alias_to_protected_is_denied() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::write(root.join("tests/fee_test.rs"), "").unwrap();
    symlink("../tests/fee_test.rs", root.join("src/alias.rs")).unwrap();
    assert!(denied(write(&root, "src/alias.rs")).contains("protected"));
}

#[test]
fn dot_dot_after_symlink_is_physical() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    symlink("../../../outside/dir", root.join("src/link")).unwrap();
    // `src/link/..` is `outside`, so the write lands outside the worktree.
    assert_eq!(write(&root, "src/link/../x"), Decision::Allow);
    fs::create_dir_all(scratch.path.join("outside/.git")).unwrap();
    denied(write(&root, "src/link/../.git/x"));
}

#[test]
fn symlinked_cwd_resolves() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    symlink("../../../outside", root.join("src/out")).unwrap();
    assert_eq!(
        decide(
            &context(&root),
            "bash",
            &json!({"command": "echo x > new.rs", "workdir": "src/out"}),
        ),
        Decision::Allow
    );
}

#[test]
fn dangling_symlink_outside_is_denied() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    symlink("../../../outside/missing/new.rs", root.join("src/out.rs")).unwrap();
    denied(write(&root, "src/out.rs"));
}

#[test]
fn symlink_loop_is_denied_with_next_action() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    symlink("b", root.join("src/a")).unwrap();
    symlink("a", root.join("src/b")).unwrap();
    denied(write(&root, "src/a"));
}

#[test]
fn in_repo_alias_inside_may_write_allowed() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::write(root.join("src/b.rs"), "").unwrap();
    symlink("b.rs", root.join("src/a.rs")).unwrap();
    assert_eq!(write(&root, "src/a.rs"), Decision::Allow);
}

#[test]
fn link_and_target_must_both_be_writable() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/notes"), "").unwrap();
    fs::write(root.join("src/b.rs"), "").unwrap();
    symlink("../docs/notes", root.join("src/alias")).unwrap();
    symlink("../src/b.rs", root.join("docs/alias")).unwrap();
    denied(write(&root, "src/alias"));
    denied(write(&root, "docs/alias"));
}

#[test]
fn protected_link_and_text_forms_are_denied() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::write(root.join("src/b.rs"), "").unwrap();
    symlink("../src/b.rs", root.join("tests/fee_test.rs")).unwrap();
    assert!(denied(write(&root, "tests/fee_test.rs")).contains("protected"));
    symlink("../src", root.join("src/link")).unwrap();
    let mut ctx = context(&root);
    ctx.protected = vec!["src/link/b.rs".into()];
    assert!(
        denied(decide(&ctx, "write", &json!({"filePath":"src/link/b.rs"}))).contains("protected")
    );
}

#[test]
fn symlink_after_missing_dot_dot_is_followed() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::write(root.join("protected.rs"), "").unwrap();
    symlink("../../../outside", root.join("src/out")).unwrap();
    symlink("../protected.rs", root.join("src/fz")).unwrap();
    let mut ctx = context(&root);
    ctx.protected.push("protected.rs".into());
    let outside = decide(
        &ctx,
        "write",
        &json!({"filePath":"src/missing/../out/x.rs"}),
    );
    let protected = decide(&ctx, "write", &json!({"filePath":"src/missing/../fz"}));
    assert!(
        matches!(&outside, Decision::Deny { .. })
            && matches!(&protected, Decision::Deny { reason, .. } if reason.contains("protected")),
        "outside: {outside:?}; protected: {protected:?}"
    );
}

#[test]
fn text_reading_of_dot_dot_is_checked_too() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::create_dir_all(root.join("src/a/b/c")).unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    symlink("a/b/c", root.join("src/deep")).unwrap();
    symlink("../src/a", root.join("docs/l")).unwrap();
    let decisions = [
        write(&root, "src/deep/../../../x"),
        write(&root, "docs/l/../x.rs"),
        decide(
            &context(&root),
            "bash",
            &json!({"command":"cd src/deep/../../.. && echo hi > x"}),
        ),
    ];
    assert!(
        decisions
            .iter()
            .all(|decision| matches!(decision, Decision::Deny { .. })),
        "write outside, write outside mayWrite, bash cd: {decisions:?}"
    );
}

#[test]
fn physical_walk_resumes_after_missing_dot_dot() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::create_dir_all(root.join("src/a/b")).unwrap();
    fs::create_dir_all(scratch.path.join("real/outside")).unwrap();
    symlink("a/b", root.join("src/l")).unwrap();
    symlink("../../../outside", root.join("src/a/out")).unwrap();
    denied(write(&root, "src/l/missing/../../out/x.rs"));
}

#[test]
fn physical_walk_finds_protected_after_missing_dot_dot() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::create_dir_all(root.join("src/a/b")).unwrap();
    fs::write(root.join("src/protected.rs"), "").unwrap();
    symlink("a/b", root.join("src/l")).unwrap();
    symlink("../protected.rs", root.join("src/a/fz")).unwrap();
    let mut ctx = context(&root);
    ctx.protected.push("src/protected.rs".into());
    let decision = decide(&ctx, "write", &json!({"filePath":"src/l/missing/../../fz"}));
    assert!(denied(decision).contains("protected"));
}
