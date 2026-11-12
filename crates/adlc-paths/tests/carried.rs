//! Existing links must be checked again at their copy or move destination.
#![cfg(unix)]

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::{fs, os::unix::fs::symlink, path::Path};

fn repo() -> (Scratch, StepContext) {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "carried").unwrap();
    for dir in ["repo/src/a/b", "repo/src/a/c", "outside"] {
        fs::create_dir_all(scratch.path.join(dir)).unwrap();
    }
    fs::write(scratch.path.join("repo/src/x"), "").unwrap();
    symlink("../../x", scratch.path.join("repo/src/a/b/up")).unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: scratch.path.join("repo").to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["src/**".into()],
        frozen: vec![],
        harness_owned: vec![],
    };
    (scratch, ctx)
}

fn denied(ctx: &StepContext, command: &str) -> (String, String) {
    match decide(ctx, "bash", &json!({"command":command})) {
        Decision::Deny { reason, next } => (reason, next),
        Decision::Allow => panic!("must deny {command}"),
    }
}

#[test]
fn kept_links_are_checked_at_their_new_depth() {
    let (_scratch, ctx) = repo();
    for command in [
        "cp -P src/a/b/up src/up",
        "cp -a src/a/b src/b",
        "mv -t src src/a/b/up",
        "git mv src/a/b/up src/up",
    ] {
        let (reason, _) = denied(&ctx, command);
        assert!(reason.contains("outside"), "{command}: {reason}");
    }
}

#[test]
fn same_depth_copy_is_allowed_but_writing_through_it_needs_another_call() {
    let (_scratch, ctx) = repo();
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"cp -P src/a/b/up src/a/c/up"})
        ),
        Decision::Allow
    );
    for command in [
        "cp -P src/a/b/up src/a/c/up && echo hi > src/a/c/up",
        "echo hi > src/a/c/up | cp -P src/a/b/up src/a/c/up",
        "cp -P src/a/b/up src/a/c/up > src/a/c/up",
    ] {
        let (_, next) = denied(&ctx, command);
        assert_eq!(
            next,
            "Run the commands separately: copy or move the link in one command, then write through it in the next, so the core can follow the link."
        );
    }
}

#[test]
fn nested_folder_links_are_found_without_following_linked_folders() {
    let (scratch, ctx) = repo();
    symlink(".", scratch.path.join("repo/src/a/b/loop")).unwrap();
    // Adding one level leaves ../../x inside src, but a later write still
    // needs the newly placed link to exist before it can be followed.
    assert_eq!(
        decide(&ctx, "bash", &json!({"command":"cp -a src/a src/z/"})),
        Decision::Allow
    );
    let (_, next) = denied(&ctx, "cp -a src/a src/z/ && echo hi > src/z/a/b/up");
    assert!(next.contains("copy or move the link"), "{next}");
}

#[test]
fn carried_folder_scan_has_a_shared_entry_limit() {
    let (scratch, ctx) = repo();
    fs::create_dir_all(scratch.path.join("repo/src/large")).unwrap();
    for index in 0..1025 {
        fs::write(scratch.path.join(format!("repo/src/large/f{index}")), "").unwrap();
    }
    let (reason, _) = denied(&ctx, "cp -a src/large src/copy");
    assert!(
        reason.contains("Cannot check the links that `src/large` carries"),
        "{reason}"
    );
    assert!(reason.contains("limit"), "{reason}");
}

#[test]
fn missing_sources_carry_nothing_and_plain_copies_do_not_keep_links() {
    let (_scratch, ctx) = repo();
    for command in [
        "cp -P src/missing src/up && echo hi > src/up",
        "mv src/missing src/up && echo hi > src/up",
        "cp src/a/b/up src/up && echo hi > src/up",
        "cp -RL src/a/b/up src/up && echo hi > src/up",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn unreadable_link_text_fails_closed() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let (scratch, ctx) = repo();
    symlink(
        OsStr::from_bytes(&[0xff]),
        scratch.path.join("repo/src/bad"),
    )
    .unwrap();
    let (reason, _) = denied(&ctx, "cp -P src/bad src/copied");
    assert!(
        reason.contains("Cannot check the links that `src/bad` carries"),
        "{reason}"
    );
    assert!(reason.contains("UTF-8"), "{reason}");
}
