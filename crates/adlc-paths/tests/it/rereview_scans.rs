//! Re-reviewed shell expansions preserve paths, redirects and literal patterns.
//! The cases without links on disk are vectors in
//! `conformance/vectors/path-rules/tool-before.jsonl` (`tool-before.rereview-scan-*`).
#![cfg(unix)]

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context() -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        protected: vec![],
        harness_owned: vec![],
        scratchpad: None,
    }
}

#[test]
fn bracket_suffixes_find_outside_links_but_runner_literals_do_not_expand() {
    let scratch = adlc_conformance::fixture::Scratch::temp("rereview-globs");
    std::fs::create_dir(scratch.path.join("repo")).unwrap();
    std::fs::create_dir(scratch.path.join("outside")).unwrap();
    std::os::unix::fs::symlink("../outside", scratch.path.join("repo/out")).unwrap();
    let mut ctx = context();
    ctx.root = scratch
        .path
        .join("repo")
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .into();
    for command in [
        "python3 gen.py ou[]t]/x",
        "python3 gen.py o[[:alpha:]]t/x",
        "cargo build --target-dir ou[]t]",
        "cargo build --target-dir o[[:alpha:]]t/x",
    ] {
        // The bracket glob may name the link `out` that leaves the worktree, which may be
        // written.
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
    for command in [
        "cargo build --target-dir 'o?t'",
        r"cargo build --target-dir o\?t",
        "cargo build --target-dir 'o*/x'",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}
