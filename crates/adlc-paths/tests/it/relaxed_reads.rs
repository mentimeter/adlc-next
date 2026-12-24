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
        ("target/protected.txt", "protected\n"),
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

fn step(root: &std::path::Path, step: &str, may_write: &[&str], protected: &[&str]) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: root.to_string_lossy().into_owned(),
        step: step.into(),
        may_write: may_write.iter().map(|text| text.to_string()).collect(),
        protected: protected.iter().map(|text| text.to_string()).collect(),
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
    let ctx = step(&repo, "build", &["crates/**"], &["target/protected.txt"]);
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
fn removals_that_git_does_not_ignore_or_that_hold_tracked_or_protected_files_stay_denied() {
    let repo = repository();
    let ctx = step(&repo, "build", &["crates/**"], &["target/protected.txt"]);
    for command in [
        // Tracked files and folders, and a mix with ignored output.
        "rm -r docs",
        "rm docs/a.md",
        "rm -r target/debug docs",
        // A folder that holds a tracked file, and one that holds a protected file.
        "rm -r target",
        "rm target/keep.txt",
        "rm target/protected.txt",
        // Not ignored: node_modules itself holds other packages.
        "rm -r node_modules",
        "rm -r node_modules/pkg",
        // The root, the git folder, other places and anything that expands.
        "rm -rf .",
        "rm -r .git",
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
fn a_removal_of_build_output_passes_in_a_planning_step() {
    let repo = repository();
    let ctx = step(&repo, "questions", &[".adlc/changes/T-x/**"], &[]);
    assert!(allowed(&ctx, "rm -r target/debug"));
    assert!(matches!(run(&ctx, "rm -r docs"), Decision::Deny { .. }));
}

#[test]
fn planning_reads_from_any_folder() {
    let repo = repository();
    let ctx = step(&repo, "questions", &[".adlc/changes/T-x/**"], &[]);
    for command in [
        "cd crates && rg a",
        "cd ./crates && ls | head",
        "git -C crates log -1",
        "git -C crates status",
        "cd docs && cat a.md",
        "cd crates/nested && git status",
        "git -C crates/nested status",
        "cd .. && ls",
        "cd /tmp && ls",
        "cd crates; ls",
        "git -C ../x status",
        "git -C /tmp status",
    ] {
        if cfg!(windows) && command == "git -C /tmp status" {
            // On a Windows root, a `-C` folder that begins with `/` without a drive is refused.
            assert!(
                matches!(run(&ctx, command), Decision::Deny { .. }),
                "{command}: {:?}",
                run(&ctx, command)
            );
            continue;
        }
        assert!(
            allowed(&ctx, command),
            "{command}: {:?}",
            run(&ctx, command)
        );
    }
    // A write keeps the step's write list, from any folder.
    for command in ["cd crates && rm a.rs", "cd crates && echo x > a.rs"] {
        assert!(
            matches!(run(&ctx, command), Decision::Deny { .. }),
            "{command}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_that_leaves_the_repository_may_be_written_through_cd() {
    let repo = repository();
    let outside = adlc_conformance::target_scratch!("relaxed-reads-outside");
    std::os::unix::fs::symlink(&*outside, repo.join("docs/out")).unwrap();
    let ctx = step(&repo, "questions", &[".adlc/changes/T-x/**"], &[]);
    assert!(allowed(&ctx, "cd docs/out && echo x > a.txt"));
}

#[test]
fn git_c_reads_from_any_folder() {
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
        assert!(allowed(&ctx, command), "{command}");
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
