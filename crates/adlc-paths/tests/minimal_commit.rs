use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::path::Path;

fn git(root: &Path, args: &[&str]) {
    let output = adlc_conformance::test_env::git()
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn repo(label: &str) -> (Scratch, StepContext) {
    let scratch = adlc_conformance::target_scratch!(label);
    let root = scratch.path.canonicalize().unwrap();
    git(&root, &["init", "--quiet", "--initial-branch=master"]);
    git(&root, &["config", "user.name", "Fixture"]);
    git(&root, &["config", "user.email", "fixture@example.test"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    std::fs::create_dir_all(root.join("tests")).unwrap();
    for path in ["a.md", "b.md", "tests/old.rs"] {
        std::fs::write(root.join(path), "base\n").unwrap();
    }
    git(&root, &["add", "."]);
    git(&root, &["commit", "--quiet", "-m", "Base"]);
    let ctx = StepContext {
        harness: "opencode".into(),
        root: root.to_str().unwrap().into(),
        step: "minimal".into(),
        may_write: vec!["**".into()],
        frozen: vec![
            "tests/old.rs".into(),
            ".adlc/changes/T-x/ticket.json".into(),
        ],
        harness_owned: vec![],
        scratchpad: None,
    };
    (scratch, ctx)
}

fn check(ctx: &StepContext, command: &str) -> Decision {
    decide(ctx, "bash", &json!({"command":command,"workdir":ctx.root}))
}

#[test]
fn minimal_accepts_plain_and_scoped_commits_of_unfrozen_files() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let (_scratch, ctx) = repo("minimal-plain");
    std::fs::write(Path::new(&ctx.root).join("a.md"), "changed\n").unwrap();
    for command in [
        "git add a.md b.md",
        "git add -- a.md b.md",
        "git add a.md && git commit -m x",
        "git add -- a.md && git commit -m x -- a.md",
        "git commit -m x",
        "git commit -am x",
        "git commit -a -m x",
        "git commit --all --quiet -m x",
        "git commit -q -m 'Two words' -- a.md",
        "git commit -m x -- a.md",
    ] {
        assert_eq!(check(&ctx, command), Decision::Allow, "{command}");
    }
    git(Path::new(&ctx.root), &["add", "a.md"]);
    assert_eq!(check(&ctx, "git commit -m x"), Decision::Allow);
    let mut build = ctx.clone();
    build.step = "build".into();
    assert!(matches!(
        check(&build, "git commit -m x"),
        Decision::Deny { .. }
    ));
}

#[test]
fn minimal_refuses_frozen_paths_and_unreadable_commit_forms() {
    let (_scratch, ctx) = repo("minimal-refused");
    for command in [
        "git add tests/old.rs",
        "git add tests",
        "git add -- tests",
        "git add .",
        "git add .adlc/changes",
        "git commit -m x -- tests",
        "git add a.md && git commit -m x; rm b.md",
        "git add a.md || git commit -m x",
        "git add a.md | git commit -m x",
        "git add a.md & git commit -m x",
        "git add a.md\n git commit -m x",
        "git commit --amend -m x",
        "git commit -F a.md",
        "git commit --no-verify -m x",
        "git commit -C HEAD",
        "git add -A",
        "git add -f a.md",
        "git add '*.md'",
        "git add :(top)a.md",
        "git add tests/../a.md",
        "git commit -m x > a.md",
        "X=y git commit -m x",
        "git -C . commit -m x",
        r"git add a\.md",
        "git add .git/config",
        "git commit -m x -- .git/config",
        "git commit -m x && git add a.md",
    ] {
        assert!(
            matches!(check(&ctx, command), Decision::Deny { .. }),
            "{command}"
        );
    }
    assert!(matches!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"git commit -m x","workdir":Path::new(&ctx.root).join("tests")})
        ),
        Decision::Deny { .. }
    ));
}

#[test]
fn minimal_checks_the_index_and_all_tracked_changes() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let (_scratch, ctx) = repo("minimal-index");
    let root = Path::new(&ctx.root);
    std::fs::write(root.join("tests/old.rs"), "changed\n").unwrap();
    // A plain commit does not include unstaged changes; -a does.
    assert_eq!(check(&ctx, "git commit -m x"), Decision::Allow);
    for command in ["git commit -am x", "git add a.md && git commit -a -m x"] {
        let Decision::Deny { reason, next } = check(&ctx, command) else {
            panic!("{command} must refuse");
        };
        assert!(reason.contains("would include frozen `tests/old.rs`"));
        assert!(next.contains("git commit -m \"<message>\" -- <paths>"));
    }
    git(root, &["add", "tests/old.rs"]);
    for command in ["git commit -m x", "git add a.md && git commit -m x"] {
        assert!(matches!(check(&ctx, command), Decision::Deny { .. }));
    }
    // An explicit path commit leaves the unrelated frozen index entry alone.
    assert_eq!(check(&ctx, "git commit -m x -- a.md"), Decision::Allow);
    git(root, &["rm", "--cached", "-f", "tests/old.rs"]);
    assert!(matches!(
        check(&ctx, "git commit -m x"),
        Decision::Deny { .. }
    ));
}

#[test]
fn minimal_unscoped_commits_fail_closed_when_git_cannot_read_the_index() {
    let scratch = adlc_conformance::target_scratch!("minimal-not-a-repo");
    std::fs::write(scratch.path.join(".git"), "invalid repository\n").unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: scratch.path.to_str().unwrap().into(),
        step: "minimal".into(),
        may_write: vec!["**".into()],
        frozen: vec!["tests/old.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    };
    let Decision::Deny { next, .. } = check(&ctx, "git commit -m x") else {
        panic!("unreadable index must refuse");
    };
    assert!(next.contains("git commit -m \"<message>\" -- <paths>"));
    assert_eq!(check(&ctx, "git commit -m x -- a.md"), Decision::Allow);
}

// The native macOS filesystem rejects non-UTF-8 file names.
#[cfg(target_os = "linux")]
#[test]
fn minimal_unscoped_commits_refuse_non_utf8_index_paths() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    use std::os::unix::ffi::OsStringExt;
    let (_scratch, ctx) = repo("minimal-non-utf8");
    let path = std::ffi::OsString::from_vec(vec![b'a', 0xff]);
    std::fs::write(Path::new(&ctx.root).join(path), "new\n").unwrap();
    git(Path::new(&ctx.root), &["add", "."]);
    let Decision::Deny { reason, next } = check(&ctx, "git commit -m x") else {
        panic!("non-UTF-8 index must refuse");
    };
    assert!(reason.contains("UTF-8"));
    assert!(next.contains("-- <paths>"));
}

fn install_hook(ctx: &StepContext) {
    let root = Path::new(&ctx.root);
    git(root, &["config", "core.hooksPath", ".husky"]);
    std::fs::create_dir(root.join(".husky")).unwrap();
    // Any entry counts, even a non-executable one.
    std::fs::write(root.join(".husky/pre-commit"), "exit 1\n").unwrap();
}

#[test]
fn minimal_refuses_commits_that_run_hooks() {
    let (_scratch, ctx) = repo("minimal-hooks");
    install_hook(&ctx);
    for command in [
        "git add a.md",
        "git add -- a.md",
        "git commit -m x",
        "git commit -m x -- a.md",
        "git add a.md && git commit -m x",
        "git -c core.hooksPath=/dev/null add a.md && git commit -m x",
        "git add a.md && git -c core.hooksPath=/dev/null commit -m x",
    ] {
        let Decision::Deny { reason, next } = check(&ctx, command) else {
            panic!("{command} must refuse");
        };
        assert!(
            reason.contains("`minimal` runs no project code"),
            "{reason}"
        );
        assert!(next.contains("-c core.hooksPath=/dev/null"), "{next}");
    }
}

#[test]
fn minimal_accepts_hooks_off_commits() {
    let (_scratch, ctx) = repo("minimal-hooks-off");
    install_hook(&ctx);
    for command in [
        "git -c core.hooksPath=/dev/null add a.md",
        "git -c core.hooksPath=/dev/null add -- a.md",
        "git -c core.hooksPath=/dev/null commit -m x",
        "git -c core.hooksPath=/dev/null commit -m x -- a.md",
        "git -c core.hooksPath=/dev/null add a.md && git -c core.hooksPath=/dev/null commit -m x",
    ] {
        assert_eq!(check(&ctx, command), Decision::Allow, "{command}");
    }
    for command in [
        "git -c core.hooksPath=.husky commit -m x",
        "git -c user.name=x commit -m x",
        "git -c core.hooksPath=/dev/null -c x=y commit -m x",
    ] {
        assert!(
            matches!(check(&ctx, command), Decision::Deny { .. }),
            "{command}"
        );
    }
}

#[test]
fn minimal_ignores_sample_hooks() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let (_scratch, ctx) = repo("minimal-sample-hooks");
    let folder = Path::new(&ctx.root).join(".git/hooks");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("pre-commit.sample"), "sample\n").unwrap();
    assert_eq!(check(&ctx, "git commit -m x"), Decision::Allow);
}

#[test]
#[cfg(unix)]
fn minimal_hook_check_denies_an_unreadable_hooks_folder() {
    use std::os::unix::fs::PermissionsExt;
    if adlc_conformance::test_env::skip_when_permissions_are_ignored(
        "minimal_hook_check_denies_an_unreadable_hooks_folder",
    ) {
        return;
    }

    let (_scratch, ctx) = repo("minimal-hooks-unreadable-folder");
    install_hook(&ctx);
    let folder = Path::new(&ctx.root).join(".husky");
    let permissions = std::fs::metadata(&folder).unwrap().permissions();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
    let decision = check(&ctx, "git commit -m x -- a.md");
    std::fs::set_permissions(&folder, permissions).unwrap();
    let Decision::Deny { reason, next } = decision else {
        panic!("unreadable hooks must refuse");
    };
    assert!(
        reason.contains("Cannot read the git hooks folder"),
        "{reason}"
    );
    assert!(next.contains("-c core.hooksPath=/dev/null"), "{next}");
}

#[test]
fn unreadable_repository_runs_no_hooks() {
    let scratch = adlc_conformance::target_scratch!("minimal-hooks-unreadable");
    std::fs::write(scratch.path.join(".git"), "invalid repository\n").unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: scratch.path.to_str().unwrap().into(),
        step: "minimal".into(),
        may_write: vec!["**".into()],
        frozen: vec!["tests/old.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    };
    for command in ["git add a.md", "git commit -m x -- a.md"] {
        assert_eq!(check(&ctx, command), Decision::Allow, "{command}");
    }
    let Decision::Deny { next, .. } = check(&ctx, "git commit -m x") else {
        panic!("unreadable index must still refuse");
    };
    assert!(
        next.contains("git commit -m \"<message>\" -- <paths>"),
        "{next}"
    );
    assert!(matches!(
        check(&ctx, "git commit -m x -- tests/old.rs"),
        Decision::Deny { .. }
    ));
}

#[test]
fn build_keeps_hooks() {
    let (_scratch, mut ctx) = repo("build-hooks");
    install_hook(&ctx);
    ctx.step = "build".into();
    assert_eq!(check(&ctx, "git commit -m x -- a.md"), Decision::Allow);
    assert!(matches!(
        check(&ctx, "git -c core.hooksPath=/dev/null commit -m x -- a.md"),
        Decision::Deny { .. }
    ));
}

#[test]
fn broad_minimal_keeps_hooks_and_narrow_minimal_checks_them() {
    let (_scratch, mut ctx) = repo("minimal-hooks-scope");
    install_hook(&ctx);
    ctx.frozen.clear();
    assert_eq!(check(&ctx, "git commit -m x -- a.md"), Decision::Allow);
    assert_eq!(check(&ctx, "git commit -m x"), Decision::Allow);
    ctx.may_write = vec!["*.md".into()];
    assert!(matches!(
        check(&ctx, "git commit -m x -- a.md"),
        Decision::Deny { .. }
    ));
    assert!(matches!(
        check(&ctx, "git commit -m x"),
        Decision::Deny { .. }
    ));
}

#[test]
fn minimal_refuses_config_hooks_even_with_the_prefix() {
    let (_scratch, ctx) = repo("minimal-config-hooks");
    let root = Path::new(&ctx.root);
    git(root, &["config", "hook.lint.event", "pre-commit"]);
    git(root, &["config", "hook.lint.command", "echo fixture"]);
    for command in [
        "git commit -m x",
        "git commit -m x -- a.md",
        "git -c core.hooksPath=/dev/null commit -m x",
        "git -c core.hooksPath=/dev/null commit -m x -- a.md",
    ] {
        let Decision::Deny { reason, next } = check(&ctx, command) else {
            panic!("{command} must refuse");
        };
        assert_eq!(
            reason,
            "This repository defines git hooks in its git config, which `-c core.hooksPath=/dev/null` does not turn off, and `minimal` runs no project code."
        );
        assert_eq!(
            next,
            "Ask the person to commit this change, or to remove the `hook.*` entries from git config, then call done."
        );
    }
}

#[test]
fn config_hook_check_ignores_other_config() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let (_scratch, ctx) = repo("minimal-other-config");
    let root = Path::new(&ctx.root);
    git(root, &["config", "fixture.command", "echo fixture"]);
    git(root, &["config", "hook.lint.event", "pre-commit"]);
    git(root, &["config", "hook.lint.description", "Fixture"]);
    for command in [
        "git commit -m x",
        "git commit -m x -- a.md",
        "git -c core.hooksPath=/dev/null commit -m x",
        "git -c core.hooksPath=/dev/null commit -m x -- a.md",
    ] {
        assert_eq!(check(&ctx, command), Decision::Allow, "{command}");
    }
}
