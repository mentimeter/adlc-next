//! Physical paths are checked without reading file content.
#![cfg(unix)]

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

fn repo() -> Scratch {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "resolve").unwrap();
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
        frozen: vec!["tests/fee_test.rs".into()],
        harness_owned: vec![],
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
        Decision::Allow => panic!("symlink write must be denied"),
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
fn symlink_to_outside_is_denied() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::write(scratch.path.join("outside/x"), "").unwrap();
    symlink("../../../outside/x", root.join("src/out.rs")).unwrap();
    denied(write(&root, "src/out.rs"));
}

#[test]
fn new_file_under_symlinked_dir_outside_is_denied() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    symlink("../../../outside", root.join("src/out")).unwrap();
    denied(write(&root, "src/out/new.rs"));
}

#[test]
fn alias_to_frozen_is_denied() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::write(root.join("tests/fee_test.rs"), "").unwrap();
    symlink("../tests/fee_test.rs", root.join("src/alias.rs")).unwrap();
    assert!(denied(write(&root, "src/alias.rs")).contains("frozen"));
}

#[test]
fn dot_dot_after_symlink_is_physical() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    symlink("../../../outside/dir", root.join("src/link")).unwrap();
    denied(write(&root, "src/link/../x"));
}

#[test]
fn symlinked_cwd_resolves() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    symlink("../../../outside", root.join("src/out")).unwrap();
    denied(decide(
        &context(&root),
        "bash",
        &json!({"command": "echo x > new.rs", "workdir": "src/out"}),
    ));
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
fn frozen_link_and_text_forms_are_denied() {
    let scratch = repo();
    let root = scratch.path.join("real/repo");
    fs::write(root.join("src/b.rs"), "").unwrap();
    symlink("../src/b.rs", root.join("tests/fee_test.rs")).unwrap();
    assert!(denied(write(&root, "tests/fee_test.rs")).contains("frozen"));
    symlink("../src", root.join("src/link")).unwrap();
    let mut ctx = context(&root);
    ctx.frozen = vec!["src/link/b.rs".into()];
    assert!(denied(decide(&ctx, "write", &json!({"filePath":"src/link/b.rs"}))).contains("frozen"));
}
