//! A folder that holds a frozen path is frozen in every guard check.

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context(frozen: &[&str]) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: frozen.iter().map(|path| path.to_string()).collect(),
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn denial(ctx: &StepContext, command: &str) -> (String, String) {
    match decide(ctx, "bash", &json!({ "command": command })) {
        Decision::Deny { reason, next } => (reason, next),
        Decision::Allow => panic!("{command} must be denied"),
    }
}

#[test]
fn recursive_chmod_of_a_folder_that_holds_a_frozen_file_is_denied() {
    let ctx = context(&["tests/a.rs"]);
    for command in [
        "chmod -R 0 tests",
        "chmod 0 tests",
        "chmod -R 0 ./tests/",
        "cd tests/.. && chmod -R 0 tests",
        "chown -R nobody tests",
        "touch tests",
    ] {
        let (reason, next) = denial(&ctx, command);
        assert_eq!(
            reason,
            "`tests` holds frozen `tests/a.rs`, so it is frozen in step `build` too; frozen files stay as they are.",
            "{command}"
        );
        assert_eq!(
            next, "Leave `tests` unchanged and change files inside **, then call done.",
            "{command}"
        );
    }
    for command in [
        "chmod -R 0 src",
        "chmod 0 tests/b.rs",
        "echo x > tests/b.rs",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({ "command": command })),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn every_folder_above_a_frozen_path_counts() {
    let ctx = context(&["tests/unit/deep/a.rs"]);
    for (command, folder) in [
        ("chmod -R 0 tests", "tests"),
        ("chmod -R 0 tests/unit", "tests/unit"),
        ("cd tests && chmod -R 0 unit/deep", "tests/unit/deep"),
    ] {
        let (reason, _) = denial(&ctx, command);
        assert!(
            reason.starts_with(&format!("`{folder}` holds frozen")),
            "{command}: {reason}"
        );
    }
}

#[test]
fn the_write_tool_cannot_write_a_frozen_folder() {
    let ctx = context(&["tests/a.rs"]);
    let decision = decide(
        &ctx,
        "write",
        &json!({ "filePath": "tests", "content": "x" }),
    );
    assert!(
        matches!(&decision, Decision::Deny { reason, .. } if reason.starts_with("`tests` holds frozen")),
        "{decision:?}"
    );
}

#[test]
fn denials_name_the_repository_root_with_a_capital_letter() {
    let ctx = context(&["tests/a.rs"]);
    let (reason, next) = denial(&ctx, "chmod -R 0 .");
    assert!(
        reason.starts_with("The repository root holds frozen"),
        "{reason}"
    );
    assert!(
        next.starts_with("Leave the repository root unchanged"),
        "{next}"
    );

    for command in ["rm -rf .", "git checkout main -- .", "git restore ."] {
        let (reason, _) = denial(&ctx, command);
        assert!(
            reason.starts_with("The repository root may hold frozen"),
            "{command}: {reason}"
        );
    }

    let mut ctx = context(&[]);
    ctx.may_write = vec!["src/**".into()];
    for command in ["chmod 0 .", "rm -rf .", "git checkout main"] {
        let (reason, _) = denial(&ctx, command);
        assert!(
            reason.contains("the repository root"),
            "{command}: {reason}"
        );
        assert!(!reason.contains("``"), "{command}: {reason}");
        assert!(!reason.contains("worktree"), "{command}: {reason}");
        assert!(
            reason.starts_with(|c: char| c.is_uppercase() || c == '`'),
            "{command}: {reason}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_frozen_glob_holds_folders_on_disk_where_it_can_match() {
    let scratch = adlc_conformance::target_scratch!("held-frozen-glob");
    let root = scratch.path.canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(root.join("src/a")).unwrap();
    std::fs::write(root.join("src/a/fee_test.rs"), "").unwrap();
    let mut ctx = context(&["**/*_test.rs"]);
    ctx.root = root.to_str().unwrap().into();
    let (reason, _) = denial(&ctx, "chmod -R 0 src/a");
    assert!(
        reason.starts_with("`src/a` holds frozen `**/*_test.rs`"),
        "{reason}"
    );
    // A file and a new folder hold nothing.
    for command in ["chmod 0 src/a/b.rs", "mkdir src/new"] {
        assert_eq!(
            decide(&ctx, "bash", &json!({ "command": command })),
            Decision::Allow,
            "{command}"
        );
    }
}
