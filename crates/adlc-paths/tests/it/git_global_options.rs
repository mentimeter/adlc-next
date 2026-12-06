//! Git global options must not move writes past the shell guard.

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide, writes_protected_file};
use adlc_paths::shell::{ShellTargets, targets};
use adlc_paths::tools::Target;
use serde_json::json;
use std::{fs, path::Path};

fn context() -> (Scratch, StepContext) {
    let scratch = adlc_conformance::target_scratch!("git-global");
    let root = scratch.path.canonicalize().unwrap().join("repo");
    for dir in ["src/nested", "tests", ".git"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::create_dir_all(scratch.path.join("outside")).unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: root.to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["src/**".into()],
        frozen: vec!["tests/**".into()],
        harness_owned: vec![],
        scratchpad: None,
    };
    (scratch, ctx)
}

fn decision(ctx: &StepContext, command: &str) -> Decision {
    decide(ctx, "bash", &json!({"command": command}))
}

fn denied(ctx: &StepContext, command: &str) {
    assert!(
        matches!(decision(ctx, command), Decision::Deny { .. }),
        "{command}"
    );
}

#[test]
fn git_folders_are_local_to_the_command_not_redirects_or_later_commands() {
    let expected = vec![
        Target {
            raw: "log".into(),
            cwd: Some("src".into()),
        },
        Target {
            raw: "file".into(),
            cwd: Some("src/nested/..".into()),
        },
        Target {
            raw: "after".into(),
            cwd: Some("src".into()),
        },
    ];
    assert_eq!(
        targets(
            "cd src && git --no-pager -C nested -C .. rm file > log && touch after",
            None
        ),
        ShellTargets::Known(expected)
    );
    assert_eq!(
        targets("git -C src -P rm file", None),
        ShellTargets::Known(vec![Target {
            raw: "file".into(),
            cwd: Some("src".into())
        }])
    );
    assert!(matches!(
        targets("git -Csrc -P rm file", None),
        ShellTargets::Unknown { .. }
    ));
    assert_eq!(
        targets("git -C '' status", None),
        ShellTargets::Known(vec![])
    );
}

#[test]
fn reads_and_writes_use_the_effective_git_folder() {
    let (_scratch, ctx) = context();
    for command in [
        "git -C src status --short",
        "git -C src log --oneline -1",
        "git -C src show HEAD",
        "git -C src rev-parse --show-toplevel",
        "git -C src branch --show-current",
        "git -C src ls-files",
        "git --no-pager -C src -C nested -C .. diff",
        "git -C src rm file.rs",
        "git -C src restore file.rs",
        "git -C src checkout -- file.rs",
        "git -C src mv a.rs b.rs",
        "git -C src rm file.rs > src/log",
    ] {
        assert_eq!(decision(&ctx, command), Decision::Allow, "{command}");
    }
    for command in [
        "git -C src branch -d other",
        "git -C tests rm file.rs",
        "git -C src -C ../tests restore file.rs",
        "git -C src -C ../tests checkout -- file.rs",
        "git -C tests mv a.rs b.rs",
        "git -C src rm file.rs > tests/log",
        "git -C src restore nested && touch src/nested/file.rs",
        "git -C src -C .. rm -r .",
    ] {
        denied(&ctx, command);
    }
}

#[test]
fn earlier_writes_cannot_change_the_repository_after_the_folder_check() {
    let (_scratch, ctx) = context();
    assert_eq!(
        decision(&ctx, "cat src/readme && git -C src rm file.rs"),
        Decision::Allow
    );
    for command in [
        "mkdir src/.git && git -C src rm file.rs",
        "cp -r src/nested src && git -C src rm file.rs",
        "cargo test && git -C src rm file.rs",
    ] {
        denied(&ctx, command);
        let mut broad = ctx.clone();
        broad.may_write = vec!["**".into()];
        broad.frozen.clear();
        denied(&broad, command);
    }
}

#[test]
fn unknown_commands_do_not_hide_an_earlier_repository_move() {
    let (_scratch, mut ctx) = context();
    fs::create_dir_all(Path::new(&ctx.root).join("src/nested/.git")).unwrap();
    ctx.may_write = vec!["**".into()];
    ctx.frozen.clear();
    for command in [
        "mv src/nested/.git src/.git && git -C src checkout -- :/ && mystery",
        "mv src/nested/.git src/.git && git -C src checkout -- :/ && git --unknown status",
        "mystery && git -C src checkout -- :/",
    ] {
        let Decision::Deny { reason, .. } = decision(&ctx, command) else {
            panic!("allowed {command}");
        };
        assert!(reason.contains("an earlier write"), "{command}: {reason}");
    }
}

#[test]
fn git_c_writers_cannot_race_with_other_writes() {
    let (scratch, ctx) = context();
    let root = Path::new(&ctx.root);
    fs::create_dir_all(root.join("src/trap/.git")).unwrap();
    let protected = scratch.path.join("outside/settings.json");
    for command in [
        "git -C src/nested rm settings.json & mv src/nested src/old && mv src/trap src/nested",
        "git -C src/nested rm settings.json | mv src/nested src/old && mv src/trap src/nested",
        "mv src/nested src/old & git -C src/nested rm settings.json",
        "mv src/nested src/old | git -C src/nested rm settings.json",
        "git -C src/nested rm settings.json | cat & mv src/nested src/old",
        "mv src/nested src/old | cat & git -C src/nested rm settings.json",
        "git -C src/nested rm settings.json && true & mv src/nested src/old",
        "git -C src/nested rm settings.json || true & mv src/nested src/old",
        "mv src/nested src/old && true & git -C src/nested rm settings.json",
        "git -C src/nested rm settings.json & mystery",
        "git -C src/nested rm settings.json | mystery",
    ] {
        denied(&ctx, command);
        let mut broad = ctx.clone();
        broad.may_write = vec!["**".into()];
        broad.frozen.clear();
        denied(&broad, command);
        assert!(
            writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
}

#[test]
fn piped_or_background_cd_cannot_hide_a_git_c_writer() {
    let (scratch, ctx) = context();
    let root = Path::new(&ctx.root);
    fs::create_dir_all(root.join("src/trap/.git")).unwrap();
    let protected = scratch.path.join("outside/settings.json");
    for command in [
        "git -C src/nested rm settings.json & cd src && mv nested old && mv trap nested",
        "git -C src/nested rm settings.json | cd src && mv nested old && mv trap nested",
        "git -C src/nested rm settings.json & cd $DIR && mystery",
        "git -C src/nested rm settings.json | cd $DIR && mystery",
        "git -C src/nested rm settings.json & cd $(printf src) && mystery",
        "git -C src/nested rm settings.json | cd `pwd` && mystery",
        "git -C src/nested rm settings.json & cd src && mystery $(printf x)",
        "mystery $(printf x) & cd src; git -C nested rm settings.json",
        "git --no-pager -C src -C nested rm settings.json & cd $DIR && mystery",
        "git -C src/nested restore settings.json & cd - && mystery",
        "git -C src/nested checkout -- settings.json | cd && mystery",
        "git -C src/nested mv old new & cd src && mystery",
        "git -C src/nested rm settings.json & mystery; cd $DIR",
        "mystery & cd src; git -C nested rm settings.json",
        "mystery | cd $DIR; git -C src/nested rm settings.json",
        "mv src/nested src/old & cd src; git -C nested rm settings.json",
        "mv src/nested src/old & echo ok; cd $DIR; git -C src/nested rm settings.json",
        "cd src | mystery; git -C nested rm settings.json",
    ] {
        denied(&ctx, command);
        let mut broad = ctx.clone();
        broad.may_write = vec!["**".into()];
        broad.frozen.clear();
        let Decision::Deny { reason, .. } = decision(&broad, command) else {
            panic!("allowed {command}");
        };
        assert!(reason.contains("git -C"), "{command}: {reason}");
        assert!(
            writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
}

#[test]
fn unreadable_lines_with_git_c_writers_fail_closed() {
    let (scratch, ctx) = context();
    let root = Path::new(&ctx.root);
    fs::create_dir_all(root.join("src/trap/.git")).unwrap();
    let protected = scratch.path.join("outside/settings.json");
    for command in [
        "git -C src/nested rm -q settings.json & (mv src/nested src/old && mv src/trap src/nested)",
        "git -C src/nested rm -q settings.json | (cd src && mv nested old && mv trap nested)",
        "git -C src/nested rm -q settings.json & echo $(mv src/nested src/old; mv src/trap src/nested)",
        "(git -C src/nested rm -q settings.json) & mv src/nested src/old",
        "cat <(git -C src/nested rm -q settings.json)",
        "echo $(git -C src/nested rm -q settings.json)",
        "echo \"$(git -C src/nested rm -q settings.json)\"",
        "echo $(echo $(git -C src/nested rm -q settings.json))",
        "echo `git -C src/nested rm -q settings.json`",
        "git -C src/nested rm -q settings.json & mv --backu src/nested src/old && mv src/trap src/nested",
        "git -C src/nested rm -q settings.json && mystery",
        "mystery && git -C src/nested rm -q settings.json",
        "git -C src/nested rm -q settings.json && echo >",
        "git -C src/nested rm -q settings.json && echo 'unfinished",
        "git -C src/nested rm 'unfinished",
        "git -C src/nested rm -q settings.json & echo $(bad; unfinished",
        "git -C src/nested rm --made-up settings.json",
        "git -C src/nested rm \"$FILE\"",
        "git -C \"$DIR\" rm settings.json",
        "git -C $(printf src/nested) rm settings.json",
        "git -C src/nested -c core.hooksPath=hooks rm settings.json",
        "git -c core.hooksPath=hooks -C src/nested rm settings.json",
        "env git -C src/nested rm -q settings.json",
        "env -S 'git -C src/nested rm -q settings.json'",
        "env -S 'git -C src/nested' rm -q settings.json",
        "command git -C src/nested rm -q settings.json",
        "busybox git -C src/nested rm -q settings.json",
        "script -q -c 'git -C src/nested rm -q settings.json' /dev/null",
        "sh -c 'git -C src/nested rm -q settings.json'",
        "eval \"git -C src/nested rm -q settings.json\"",
        "eval \"git -C src/nested rm -q settings.json\" & mv src/nested src/old",
        "eval -- 'git' '-C' src/nested rm -q settings.json",
        "eval \"git -C src/nested rm $FILE\"",
        "find src -exec git -C src/nested rm -q settings.json \\;",
        "find src -exec git -C src/nested rm -q settings.json \\; & mv src/nested src/old",
        "find src -execdir git -C nested rm -q settings.json \\;",
        "find src -execdir git -C nested rm -q settings.json \\; | mv src/nested src/old",
        "find src -exec echo test \\; -exec git -C src/nested rm -q settings.json \\;",
        "find src -execdir env git -C nested rm -q settings.json {} +",
        "gfind src -ok git -C src/nested rm settings.json \\;",
        "bfs src -okdir git -C nested rm settings.json \\;",
        "git -C src/nested rm settings.json && cat <<EOF\nx\nEOF",
    ] {
        denied(&ctx, command);
        let mut broad = ctx.clone();
        broad.may_write = vec!["**".into()];
        broad.frozen.clear();
        denied(&broad, command);
        assert!(
            writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
    let deeply_wrapped = format!("{}git -C src/nested rm -q settings.json", "env ".repeat(12));
    denied(&ctx, &deeply_wrapped);
    let mut broad = ctx.clone();
    broad.may_write = vec!["**".into()];
    broad.frozen.clear();
    denied(&broad, &deeply_wrapped);
    assert!(writes_protected_file(
        root,
        &protected,
        "bash",
        &json!({"command": deeply_wrapped})
    ));
}

#[test]
fn unreadable_lines_without_git_c_writers_keep_their_existing_behavior() {
    let (scratch, mut ctx) = context();
    let root = Path::new(&ctx.root);
    let protected = scratch.path.join("outside/settings.json");
    ctx.may_write = vec!["**".into()];
    ctx.frozen.clear();
    for command in [
        "git -C src/nested status && mystery",
        "git -C src/nested log --oneline -1 | (cat)",
        "sh -c 'git -C src/nested status'",
        "env git -C src/nested status",
        "eval \"git -C src/nested status\"",
        "eval \"printf '%s' 'git -C src/nested rm settings.json'\"",
        "find src -exec git -C src/nested status \\;",
        "find src -exec printf '%s' 'git -C src/nested rm settings.json' \\;",
        "find src -exec printf '%s' -exec git -C src/nested rm settings.json \\;",
        "printf '%s' 'git -C src/nested rm settings.json' && mystery",
        "printf '%s' '$(git -C src/nested rm settings.json)' && mystery",
        "echo safe # $(git -C src/nested rm settings.json)\nmystery",
        "printf '%s' 'git -C src/nested rm settings.json' >",
        "cat src/readme && mystery",
        "git -C src/nested rm settings.json && cat src/readme",
        "git -C src/nested rm settings.json; touch src/other",
    ] {
        // On a Windows root the guard denies an unquoted backslash, such as the one in
        // `\;`, before it reads the rest of the line. That is stricter, not weaker.
        if cfg!(windows) && command.contains("\\;") {
            assert!(
                matches!(
                    decision(&ctx, command),
                    Decision::Deny { ref reason, .. } if reason.contains("unquoted `\\`")
                ),
                "{command}"
            );
        } else {
            assert_eq!(decision(&ctx, command), Decision::Allow, "{command}");
        }
        assert!(
            !writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
}

#[test]
fn piped_or_background_cd_without_a_git_c_writer_keeps_its_existing_behavior() {
    let (scratch, mut ctx) = context();
    let root = Path::new(&ctx.root);
    let protected = scratch.path.join("outside/settings.json");
    ctx.may_write = vec!["**".into()];
    ctx.frozen.clear();
    for command in [
        "git -C src/nested log --oneline -1 & cd src && cat readme",
        "git -C src/nested log --oneline -1 | cd src && cat readme",
        "echo hi & cd src && cat readme",
    ] {
        assert_eq!(decision(&ctx, command), Decision::Allow, "{command}");
        assert!(
            !writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
    for command in [
        "cd src && git -C nested rm settings.json",
        "cd src && git -C nested rm settings.json | cat",
        "git -C src/nested rm settings.json | cat && cd src",
    ] {
        assert_eq!(decision(&ctx, command), Decision::Allow, "{command}");
        assert!(
            !writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
}

#[test]
fn git_c_writers_allow_read_only_pipeline_or_background_companions() {
    let (scratch, ctx) = context();
    let root = Path::new(&ctx.root);
    let protected = scratch.path.join("outside/settings.json");
    for command in [
        "git -C src/nested rm settings.json | cat",
        "cat src/readme | git -C src/nested rm settings.json",
        "git -C src/nested rm settings.json & cat src/readme",
        "cat src/readme & git -C src/nested rm settings.json",
        "git -C src/nested rm settings.json && true & cat src/readme",
        "cat src/readme && git -C src/nested rm settings.json & cat src/readme",
    ] {
        assert_eq!(decision(&ctx, command), Decision::Allow, "{command}");
        assert!(
            !writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
}

#[test]
fn recursive_removal_transfer_and_restore_keep_the_git_folder() {
    let (_scratch, mut ctx) = context();
    ctx.frozen.push("src/nested/**".into());
    for command in [
        "git -C src rm -r .",
        "git -C src rm 'nested/*'",
        "git -C src mv nested other",
        "git -C src restore nested",
        "git -C src checkout -- nested",
    ] {
        denied(&ctx, command);
    }
    assert_eq!(decision(&ctx, "git -C src rm other.rs"), Decision::Allow);
}

#[test]
fn outside_git_reads_are_allowed_but_writes_and_redirects_are_checked() {
    let (scratch, ctx) = context();
    let outside = scratch.path.join("outside");
    for command in [
        "git -C ../adlc-next log --oneline -1".to_string(),
        format!("git -C '{}' log --oneline -1", outside.display()),
        format!("git -C '{}' log --oneline -1 > src/log", outside.display()),
    ] {
        assert_eq!(decision(&ctx, &command), Decision::Allow, "{command}");
    }
    for command in [
        format!("git -C '{}' rm file", outside.display()),
        format!("git -C '{}' -C '{}' rm src/a", outside.display(), ctx.root),
        format!(
            "git -C '{}' log --oneline -1 > tests/log",
            outside.display()
        ),
        "git -C .. rm file".into(),
        "git -C .git rm file".into(),
    ] {
        denied(&ctx, &command);
        let mut broad = ctx.clone();
        broad.may_write = vec!["**".into()];
        broad.frozen.clear();
        if !command.contains("> tests/log") {
            denied(&broad, &command);
        }
    }
}

#[test]
fn unsupported_global_options_keep_the_existing_unknown_command_rule() {
    let (_scratch, ctx) = context();
    for command in [
        "git -C $DIR status",
        "git -C",
        "git -c core.hooksPath=src status",
        "git -calias.status='!touch src/x' status",
        "git --config-env=core.pager=VALUE status",
        "git --work-tree=src status",
        "git --unknown status",
    ] {
        denied(&ctx, command);
        assert!(
            matches!(targets(command, None), ShellTargets::Unknown { .. }),
            "{command}"
        );
    }
    let mut broad = ctx.clone();
    broad.may_write = vec!["**".into()];
    broad.frozen.clear();
    for command in ["git -c core.hooksPath=src status", "git --unknown status"] {
        assert_eq!(decision(&broad, command), Decision::Allow, "{command}");
    }
}

#[test]
fn git_c_cannot_select_a_nested_or_bare_repository() {
    let (_scratch, mut ctx) = context();
    let root = Path::new(&ctx.root);
    fs::write(root.join("src/nested/.git"), "gitdir: /outside\n").unwrap();
    fs::create_dir_all(root.join("src/bare/objects")).unwrap();
    fs::create_dir_all(root.join("src/bare/refs")).unwrap();
    fs::write(root.join("src/bare/HEAD"), "ref: refs/heads/main\n").unwrap();
    for command in [
        "git -C src/nested rm file.rs",
        "git -C src/bare rm file.rs",
        "git -C src/missing rm file.rs",
    ] {
        denied(&ctx, command);
        ctx.may_write = vec!["**".into()];
        ctx.frozen.clear();
        denied(&ctx, command);
    }
}

#[test]
fn protected_file_scan_keeps_effective_folders_even_outside_the_repo() {
    let (scratch, ctx) = context();
    let root = Path::new(&ctx.root);
    let inside = root.join("src/settings.json");
    let outside = scratch.path.join("outside/settings.json");
    for (protected, command) in [
        (
            inside,
            "git -C src -C nested -C .. rm settings.json".to_string(),
        ),
        (
            root.join("src/nested/settings.json"),
            "git -C src restore nested".to_string(),
        ),
        (
            root.join("src/nested/settings.json"),
            "git -C src mv nested other".to_string(),
        ),
        (
            root.join("src/settings.json"),
            "git -C src rm settings.json && git --unknown status".to_string(),
        ),
        (
            root.join("src/settings.json"),
            "git --unknown status && git -C src rm settings.json".to_string(),
        ),
        (
            outside.clone(),
            format!(
                "git -C '{}' rm settings.json",
                outside.parent().unwrap().display()
            ),
        ),
    ] {
        assert!(
            writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
}

#[test]
fn protected_file_scan_conservatively_treats_uncertain_named_git_c_writes() {
    let (scratch, ctx) = context();
    let root = Path::new(&ctx.root);
    let protected = scratch.path.join("outside/settings.json");
    fs::create_dir_all(root.join("src/nested-repo/.git")).unwrap();
    for command in [
        "git -C ../outside rm unrelated.json",
        "git -C src/missing rm unrelated.json",
        "git -C src/nested-repo rm unrelated.json",
        "touch src/unrelated && git -C src/nested rm unrelated.json",
        "git -C ../outside checkout -- unrelated.json",
    ] {
        assert!(
            writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
    for command in [
        "git -C ../outside status",
        "git -C src/nested rm unrelated.json",
        "cat src/readme && git -C src/nested rm unrelated.json",
    ] {
        assert!(
            !writes_protected_file(root, &protected, "bash", &json!({"command": command})),
            "{command}"
        );
    }
}

#[test]
fn protected_file_scan_checks_outside_whole_worktree_pathspecs() {
    let (scratch, ctx) = context();
    let root = Path::new(&ctx.root);
    let outside = scratch.path.join("outside");
    fs::create_dir_all(outside.join("nested")).unwrap();
    let protected = outside.join("path/to/settings.json");
    for folder in [&outside, &outside.join("nested")] {
        for subcommand in ["checkout -- :/", "restore :/", "rm :/path/to/settings.json"] {
            let command = format!("git -C '{}' {subcommand}", folder.display());
            assert!(
                writes_protected_file(root, &protected, "bash", &json!({"command": command})),
                "{command}"
            );
        }
    }
    assert!(!writes_protected_file(
        root,
        &protected,
        "bash",
        &json!({"command": "git -C src checkout -- :/"})
    ));
    assert!(!writes_protected_file(
        root,
        &protected,
        "bash",
        &json!({"command": format!("git -C '{}' log --oneline -1", outside.display())})
    ));
    assert!(writes_protected_file(
        root,
        &protected,
        "bash",
        &json!({"command": "mv src/nested/.git src/.git && git -C src checkout -- :/"})
    ));
}

#[test]
fn windows_git_root_relative_folders_are_not_joined_as_relative() {
    for root in [r"C:\work\repo", r"\\server\share\repo"] {
        let mut ctx = StepContext {
            harness: "opencode".into(),
            root: root.into(),
            step: "build".into(),
            may_write: vec!["**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        for command in [
            r"git -C '\outside' rm file",
            r"git -C '\outside' checkout -- :/",
            "git -C /outside rm file",
            r"git -C src -C '\outside' rm file",
            r"git -C src -C '\outside' log --oneline -1",
            "git -C /outside status",
        ] {
            denied(&ctx, command);
            ctx.frozen = vec!["tests/**".into()];
            denied(&ctx, command);
            ctx.frozen.clear();
        }
        assert_eq!(decision(&ctx, "git -C src rm file"), Decision::Allow);
    }
}

#[cfg(unix)]
#[test]
fn git_c_does_not_hide_symlink_escapes_or_restored_links() {
    use std::os::unix::fs::symlink;
    let (scratch, mut ctx) = context();
    let root = Path::new(&ctx.root);
    symlink(scratch.path.join("outside"), root.join("src/outside")).unwrap();
    symlink(root.join("tests"), root.join("src/frozen")).unwrap();
    denied(&ctx, "git -C src/outside rm file.rs");
    denied(&ctx, "git -C src/frozen rm file.rs");
    ctx.may_write = vec!["**".into()];
    ctx.frozen.clear();
    denied(&ctx, "git -C src/outside -C .. rm file.rs");
    denied(
        &ctx,
        "git -C src restore nested && touch src/nested/file.rs",
    );
}
