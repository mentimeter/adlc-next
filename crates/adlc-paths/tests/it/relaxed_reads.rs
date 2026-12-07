//! The read-only work that a step allows inside a run: removal of ignored build output,
//! and `cd` or `git -C` into folders of the repository (contract section 8, "Planning
//! steps" and "Build output that git ignores").

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn git(root: &std::path::Path, args: &[&str]) {
    let out = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(root)
        .output()
        .expect("git is needed for these tests");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repository with ignored build output, tracked files and a nested repository.
fn repository() -> Scratch {
    let dir = adlc_conformance::target_scratch!("relaxed-reads");
    git(&dir, &["init", "-q"]);
    for (path, text) in [
        (".gitignore", "target/\nnode_modules/.cache/\n"),
        ("docs/a.md", "a\n"),
        ("crates/a.rs", "a\n"),
        ("target/debug/out.bin", "x\n"),
        ("target/keep.txt", "kept\n"),
        ("target/frozen.txt", "frozen\n"),
        ("node_modules/.cache/x.json", "{}\n"),
        ("node_modules/pkg/index.js", "x\n"),
        ("crates/nested/src/lib.rs", "x\n"),
    ] {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(&dir.join("crates/nested"), &["init", "-q"]);
    git(&dir, &["add", ".gitignore", "docs", "crates/a.rs"]);
    git(&dir, &["add", "-f", "target/keep.txt"]);
    dir
}

fn step(root: &std::path::Path, step: &str, may_write: &[&str], frozen: &[&str]) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: root.to_string_lossy().into_owned(),
        step: step.into(),
        may_write: may_write.iter().map(|text| text.to_string()).collect(),
        frozen: frozen.iter().map(|text| text.to_string()).collect(),
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn run(ctx: &StepContext, command: &str) -> Decision {
    decide(ctx, "bash", &json!({ "command": command }))
}

fn allowed(ctx: &StepContext, command: &str) -> bool {
    run(ctx, command) == Decision::Allow
}

#[test]
fn a_plain_removal_of_ignored_untracked_output_passes_the_write_list() {
    let repo = repository();
    let ctx = step(&repo, "build", &["crates/**"], &["target/frozen.txt"]);
    for command in [
        "rm -rf target/debug",
        "rm -r target/debug",
        "rm target/debug/out.bin",
        "rm -rf node_modules/.cache",
        "rm -r node_modules/.cache/x.json",
        "rm -rf -- target/debug",
    ] {
        assert!(
            allowed(&ctx, command),
            "{command}: {:?}",
            run(&ctx, command)
        );
    }
}

#[test]
fn removals_that_git_does_not_ignore_or_that_hold_tracked_or_frozen_files_stay_denied() {
    let repo = repository();
    let ctx = step(&repo, "build", &["crates/**"], &["target/frozen.txt"]);
    for command in [
        // Tracked files and folders, and a mix with ignored output.
        "rm -r docs",
        "rm docs/a.md",
        "rm -r target/debug docs",
        // A folder that holds a tracked file, and one that holds a frozen file.
        "rm -r target",
        "rm target/keep.txt",
        "rm target/frozen.txt",
        // Not ignored: node_modules itself holds other packages.
        "rm -r node_modules",
        "rm -r node_modules/pkg",
        // The root, the git folder, other places and anything that expands.
        "rm -rf .",
        "rm -r .git",
        "rm -r ../outside",
        "rm -rf target/debug/*",
        "rm -rf $DIR",
        // A redirect, or another option, keeps the write rule.
        "rm -r target/debug > out.txt",
        "rm -ri target/debug",
        "rm -r target/debug && touch docs/b.md",
    ] {
        assert!(
            matches!(run(&ctx, command), Decision::Deny { .. }),
            "{command}"
        );
    }
}

#[test]
fn a_removal_in_a_planning_step_stays_denied() {
    let repo = repository();
    let ctx = step(&repo, "questions", &[".adlc/changes/T-x/**"], &[]);
    assert!(matches!(
        run(&ctx, "rm -r target/debug"),
        Decision::Deny { .. }
    ));
}

#[test]
fn planning_reads_from_a_folder_inside_the_repository_but_not_a_nested_repository() {
    let repo = repository();
    let ctx = step(&repo, "questions", &[".adlc/changes/T-x/**"], &[]);
    for command in [
        "cd crates && rg a",
        "cd ./crates && ls | head",
        "git -C crates log -1",
        "git -C crates status",
        "cd docs && cat a.md",
    ] {
        assert!(
            allowed(&ctx, command),
            "{command}: {:?}",
            run(&ctx, command)
        );
    }
    for command in [
        "cd crates/nested && git status",
        "git -C crates/nested status",
        "cd .. && ls",
        "cd /tmp && ls",
        "cd crates && rm a.rs",
        "cd crates; ls",
        "cd crates && echo x > a.rs",
        "git -C ../x status",
        "git -C /tmp status",
    ] {
        assert!(
            matches!(run(&ctx, command), Decision::Deny { .. }),
            "{command}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_that_leaves_the_repository_gets_no_writes_through_cd() {
    let repo = repository();
    let outside = adlc_conformance::target_scratch!("relaxed-reads-outside");
    std::os::unix::fs::symlink(&*outside, repo.join("docs/out")).unwrap();
    let ctx = step(&repo, "questions", &[".adlc/changes/T-x/**"], &[]);
    assert!(matches!(
        run(&ctx, "cd docs/out && echo x > a.txt"),
        Decision::Deny { .. }
    ));
}

#[test]
fn git_c_is_not_read_from_the_folder_of_an_earlier_cd_or_an_earlier_c() {
    let repo = repository();
    // A plain folder at the root with the name of the nested repository below `crates`.
    std::fs::create_dir_all(repo.join("nested")).unwrap();
    let ctx = step(&repo, "questions", &[".adlc/changes/T-x/**"], &[]);
    for command in [
        "cd crates && git -C nested status",
        "cd crates && git -C nested log -1",
        "git -C crates -C nested status",
        "git -C crates -C . -C nested status",
    ] {
        assert!(
            matches!(run(&ctx, command), Decision::Deny { .. }),
            "{command}"
        );
    }
    for command in [
        "cd crates && git log -1",
        "cd crates && git -C . status",
        "git -C crates -C . status",
    ] {
        assert!(
            allowed(&ctx, command),
            "{command}: {:?}",
            run(&ctx, command)
        );
    }
}
