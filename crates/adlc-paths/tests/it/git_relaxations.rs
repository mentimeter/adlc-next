//! `git worktree add` and `git fetch` in a real repository (contract section 8, "A separate
//! worktree" and "`git fetch`"). The vectors use synthetic roots. These tests need a `.git`
//! folder, a checked-out branch, a config file and links. All repositories are synthetic.

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Repo {
    _scratch: Scratch,
    base: PathBuf,
    root: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let status = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .expect("git is needed for these tests");
    assert!(status.success(), "git {args:?} failed in {}", dir.display());
}

fn repo(label: &str) -> Repo {
    let scratch = adlc_conformance::target_scratch!(label);
    let base = adlc_conformance::test_paths::plain_canonical(&scratch.path);
    let root = base.join("repo");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "--quiet", "--initial-branch=feature"]);
    git(&root, &["config", "user.name", "Fixture"]);
    git(&root, &["config", "user.email", "fixture@example.test"]);
    git(&root, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
    Repo {
        _scratch: scratch,
        base,
        root,
    }
}

fn context(root: &Path, step: &str, may_write: &[&str]) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: root.to_str().unwrap().into(),
        step: step.into(),
        may_write: may_write.iter().map(|path| path.to_string()).collect(),
        protected: vec![],
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn run(ctx: &StepContext, command: &str) -> Decision {
    decide(
        ctx,
        "bash",
        &json!({"command": command, "workdir": ctx.root}),
    )
}

fn denied(ctx: &StepContext, command: &str) -> String {
    match run(ctx, command) {
        Decision::Deny { reason, .. } => reason,
        Decision::Allow | Decision::AllowWithWarning { .. } => {
            panic!("{} was allowed in {}", command, ctx.step)
        }
    }
}

const STEPS: [(&str, &[&str]); 3] = [
    ("questions", &[".adlc/changes/T-x/**"]),
    ("build", &["src/**"]),
    ("static-checks", &[]),
];

#[test]
fn a_sibling_folder_passes_in_every_step() {
    let r = repo("worktree-sibling");
    for (step, may_write) in STEPS {
        let ctx = context(&r.root, step, may_write);
        for command in [
            "git worktree add -b topic ../other main".to_string(),
            format!("git worktree add --detach {}/other HEAD", r.base.display()),
            "git worktree add ../repo-copy".to_string(),
        ] {
            let decision = run(&ctx, &command);
            if cfg!(windows) {
                assert!(
                    matches!(decision, Decision::Deny { .. }),
                    "{step}: {command}: {decision:?}"
                );
            } else {
                assert_eq!(decision, Decision::Allow, "{step}: {command}");
            }
        }
    }
}

#[test]
fn a_folder_in_or_around_this_worktree_is_refused() {
    let r = repo("worktree-inside");
    fs::create_dir_all(r.root.join("src/deep")).unwrap();
    for (step, may_write) in STEPS {
        let ctx = context(&r.root, step, may_write);
        for command in [
            "git worktree add other",
            "git worktree add src/new",
            "git worktree add src/deep/../new",
            "git worktree add .",
            "git worktree add ..",
            "git worktree add ../repo",
            "git worktree add ../repo/x",
            "git worktree add ../other/../repo/x",
            "git worktree add .git/x",
            "git worktree add .git/adlc-next/x",
        ] {
            denied(&ctx, command);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_link_cannot_lead_into_this_worktree_or_its_git_folder() {
    let r = repo("worktree-links");
    fs::create_dir_all(r.root.join("src")).unwrap();
    std::os::unix::fs::symlink(&r.root, r.base.join("alias")).unwrap();
    std::os::unix::fs::symlink(r.root.join("src"), r.base.join("into-src")).unwrap();
    std::os::unix::fs::symlink(r.root.join(".git"), r.base.join("into-git")).unwrap();
    let ctx = context(&r.root, "build", &["src/**"]);
    for command in [
        "git worktree add ../alias/x",
        "git worktree add ../into-src/x",
        "git worktree add ../into-git/x",
        "git worktree add ../into-git/adlc-next/x",
        "git worktree add ../alias",
        "git worktree add ../into-src/../repo/x",
    ] {
        denied(&ctx, command);
    }
}

#[test]
fn a_linked_worktree_may_not_add_into_the_shared_git_folder() {
    let r = repo("worktree-linked");
    let linked = r.base.join("linked");
    git(
        &r.root,
        &["worktree", "add", "--quiet", linked.to_str().unwrap()],
    );
    let ctx = context(&linked, "build", &["src/**"]);
    let decide_worktree = run(&ctx, "git worktree add -b topic ../third HEAD");
    if cfg!(windows) {
        assert!(
            matches!(decide_worktree, Decision::Deny { .. }),
            "{decide_worktree:?}"
        );
    } else {
        assert_eq!(decide_worktree, Decision::Allow);
    }
    for command in [
        format!("git worktree add {}/x", r.root.join(".git").display()),
        format!(
            "git worktree add {}/adlc-next/x",
            r.root.join(".git").display()
        ),
        "git worktree add ../linked/x".to_string(),
    ] {
        denied(&ctx, &command);
    }
}

#[test]
fn the_working_folder_must_be_in_this_worktree_and_no_nested_repository() {
    let r = repo("worktree-workdir");
    fs::create_dir_all(r.root.join("src")).unwrap();
    let nested = r.root.join("vendor/lib");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    let ctx = context(&r.root, "build", &["src/**"]);
    let with = |workdir: &str, folder: &str| {
        decide(
            &ctx,
            "bash",
            &json!({"command": format!("git worktree add {folder}"), "workdir": workdir}),
        )
    };
    // From `src`, `../../x` is beside the repository, and `../x` is inside it.
    if cfg!(windows) {
        assert!(matches!(with("src", "../../x"), Decision::Deny { .. }));
    } else {
        assert_eq!(with("src", "../../x"), Decision::Allow);
    }
    assert!(matches!(with("src", "../x"), Decision::Deny { .. }));
    assert!(matches!(
        with("vendor/lib", "../../../x"),
        Decision::Deny { .. }
    ));
    assert!(matches!(with("..", "x"), Decision::Deny { .. }));
    // The planning steps run only at the repository root.
    let planning = context(&r.root, "questions", &[".adlc/changes/T-x/**"]);
    assert!(matches!(
        decide(
            &planning,
            "bash",
            &json!({"command": "git worktree add ../x", "workdir": "src"})
        ),
        Decision::Deny { .. }
    ));
}

#[test]
fn a_fetch_may_not_write_the_checked_out_branch() {
    let r = repo("fetch-branch");
    for (step, may_write) in STEPS {
        let ctx = context(&r.root, step, may_write);
        for command in ["git fetch", "git fetch origin"] {
            assert_eq!(run(&ctx, command), Decision::Allow, "{step}: {command}");
        }
        for command in [
            "git fetch origin +main:feature",
            "git fetch origin main:refs/heads/feature",
            "git fetch origin main:FEATURE",
            "git fetch origin 'refs/heads/*:refs/heads/*'",
            "git fetch origin main:HEAD",
            "git fetch origin main:refs/adlc/cert",
            "git fetch origin main:adlc/cert",
        ] {
            denied(&ctx, command);
        }
    }
}

#[test]
fn a_detached_head_has_no_branch_to_protect() {
    let r = repo("fetch-detached");
    git(&r.root, &["checkout", "--quiet", "--detach"]);
    let ctx = context(&r.root, "build", &["src/**"]);
    assert_eq!(run(&ctx, "git fetch origin main:feature"), Decision::Allow);
    denied(&ctx, "git fetch origin main:refs/adlc/cert");
}

#[test]
fn a_fetch_refspec_in_the_config_is_read_too() {
    let r = repo("fetch-config");
    git(
        &r.root,
        &[
            "config",
            "remote.origin.url",
            "https://example.invalid/r.git",
        ],
    );
    git(
        &r.root,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    let ctx = context(&r.root, "build", &["src/**"]);
    assert_eq!(run(&ctx, "git fetch"), Decision::Allow);
    for refspec in ["+refs/adlc/*:refs/adlc/*", "+refs/heads/*:refs/heads/*"] {
        git(
            &r.root,
            &["config", "--add", "remote.origin.fetch", refspec],
        );
        let reason = denied(&ctx, "git fetch");
        assert!(reason.contains("repository config"), "{reason}");
        assert!(reason.contains(refspec), "{reason}");
        denied(&ctx, "git fetch origin main");
        git(
            &r.root,
            &["config", "--unset", "remote.origin.fetch", &regex(refspec)],
        );
    }
}

fn regex(refspec: &str) -> String {
    refspec.replace('*', "\\*").replace('+', "\\+")
}

#[test]
fn a_fetch_in_a_linked_worktree_reads_that_worktrees_branch() {
    let r = repo("fetch-linked");
    let linked = r.base.join("linked");
    git(
        &r.root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "topic",
            linked.to_str().unwrap(),
        ],
    );
    let ctx = context(&linked, "build", &["src/**"]);
    assert_eq!(run(&ctx, "git fetch origin main:feature"), Decision::Allow);
    denied(&ctx, "git fetch origin main:topic");
}

#[test]
fn a_forced_fetch_may_not_write_the_mirror_of_the_adlc_refs() {
    let r = repo("fetch-mirror");
    for (step, may_write) in STEPS {
        let ctx = context(&r.root, step, may_write);
        for command in [
            "git fetch origin '+refs/heads/main:refs/heads/adlc/cert/x'",
            "git fetch origin +main:refs/heads/adlc/evidence/x",
            "git fetch origin main:refs/heads/ADLC/cert/x",
            "git fetch origin main:heads/adlc/cert/x",
        ] {
            let reason = denied(&ctx, command);
            assert!(reason.contains("refs/heads/adlc/"), "{command}: {reason}");
        }
        assert_eq!(
            run(&ctx, "git fetch origin main:refs/heads/adlcx"),
            Decision::Allow,
            "{step}"
        );
    }
}

/// Adds a fetch refspec through a path that a raw read of `.git/config` does not see.
fn bad_refspec_through(r: &Repo, how: &str) {
    const BAD: &str = "+refs/adlc/*:refs/adlc/*";
    match how {
        "include" => {
            let extra = r.base.join("extra.cfg");
            fs::write(&extra, format!("[remote \"origin\"]\n\tfetch = {BAD}\n")).unwrap();
            git(
                &r.root,
                &["config", "include.path", extra.to_str().unwrap()],
            );
        }
        "continued" => {
            let config = r.root.join(".git/config");
            let mut text = fs::read_to_string(&config).unwrap();
            text.push_str("[remote \"origin\"]\n\tfetch = +refs/adlc/*:\\\nrefs/adlc/*\n");
            fs::write(config, text).unwrap();
        }
        "worktree" => {
            git(&r.root, &["config", "extensions.worktreeConfig", "true"]);
            git(
                &r.root,
                &["config", "--worktree", "remote.origin.fetch", BAD],
            );
        }
        other => panic!("{other}"),
    }
}

#[test]
fn a_refspec_that_a_raw_read_of_the_config_misses_is_still_refused() {
    for how in ["include", "continued", "worktree"] {
        let r = repo(&format!("fetch-config-{how}"));
        git(
            &r.root,
            &[
                "config",
                "remote.origin.url",
                "https://example.invalid/r.git",
            ],
        );
        let ctx = context(&r.root, "build", &["src/**"]);
        assert_eq!(run(&ctx, "git fetch origin"), Decision::Allow, "{how}");
        bad_refspec_through(&r, how);
        for command in ["git fetch", "git fetch origin", "git fetch origin main"] {
            let reason = denied(&ctx, command);
            assert!(reason.contains("repository config"), "{how}: {reason}");
            assert!(reason.contains("refs/adlc"), "{how}: {reason}");
        }
    }
}

#[test]
fn a_remote_only_fetch_reads_that_remotes_refspecs() {
    let r = repo("fetch-config-remote");
    git(
        &r.root,
        &[
            "config",
            "remote.upstream.url",
            "https://example.invalid/u.git",
        ],
    );
    git(
        &r.root,
        &[
            "config",
            "remote.upstream.fetch",
            "+refs/adlc/*:refs/adlc/*",
        ],
    );
    let ctx = context(&r.root, "build", &["src/**"]);
    assert_eq!(run(&ctx, "git fetch origin"), Decision::Allow);
    denied(&ctx, "git fetch upstream");
    // A plain fetch may use any remote, so it reads them all.
    denied(&ctx, "git fetch");
}

#[test]
fn a_config_that_git_cannot_read_refuses_every_fetch() {
    let r = repo("fetch-config-broken");
    let config = r.root.join(".git/config");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("[remote\n");
    fs::write(config, text).unwrap();
    let ctx = context(&r.root, "build", &["src/**"]);
    for command in ["git fetch", "git fetch origin main"] {
        let reason = denied(&ctx, command);
        assert!(reason.contains("git cannot list"), "{reason}");
    }
}
