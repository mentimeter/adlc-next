use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn build_context(step: &str, root: &str) -> StepContext {
    let mut may_write = match step {
        "build" | "static-checks" => vec!["**"],
        _ => vec![
            "tests/**/*.rs",
            "**/tests/**/*.rs",
            "**/*.test.ts",
            "**/*.spec.ts",
            "**/__tests__/**",
        ],
    };
    if step == "mutation" {
        may_write.push(".adlc/changes/T-x/mutation.json");
    }
    StepContext {
        harness: "opencode".into(),
        root: root.into(),
        step: step.into(),
        may_write: may_write.into_iter().map(String::from).collect(),
        protected: vec!["tests/old.rs".into(), "tests".into(), "".into()],
        harness_owned: vec![],
        scratchpad: None,
    }
}

#[test]
fn scoped_commits_require_may_write_to_cover_folders() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let scratch = adlc_conformance::target_scratch!("scoped-commit-folders");
    let root = scratch.path.canonicalize().unwrap();
    std::fs::create_dir_all(root.join("tests/x.rs")).unwrap();
    std::fs::write(root.join("tests/x.rs/notes.txt"), "notes").unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    let mut ctx = build_context("test-first", root.to_str().unwrap());
    ctx.may_write = vec!["tests/**/*.rs".into()];
    for command in ["git add -- tests/x.rs", "git commit -m m -- tests/x.rs"] {
        let decision = decide(&ctx, "bash", &json!({"command": command}));
        let Decision::Deny { next, .. } = decision else {
            panic!("{command}: {decision:?}");
        };
        assert!(next.contains("Name changed files"), "{command}: {next}");
    }
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command": "git add -- tests/x.rs/a.rs"})
        ),
        Decision::Allow
    );
    let ctx = build_context("build", root.to_str().unwrap());
    assert_eq!(
        decide(&ctx, "bash", &json!({"command": "git add -- src"})),
        Decision::Allow
    );

    adlc_conformance::test_env::git_in(&root, &["init", "-q"]).unwrap();
    for path in [
        "app/[id]/page.test.tsx",
        "app/[id]/outside.tsx",
        "app/other/page.test.tsx",
    ] {
        std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        std::fs::write(root.join(path), "test\n").unwrap();
    }
    let mut ctx = build_context("test-first", root.to_str().unwrap());
    ctx.may_write = vec!["**/*.test.tsx".into()];
    ctx.protected = vec!["app/d/page.test.tsx".into()];
    for (command, allowed) in [
        ("git add -- 'app/[id]/page.test.tsx'", true),
        ("git add -- app/[id]/page.test.tsx", true),
        ("git commit -m x -- 'app/[id]/page.test.tsx'", true),
        ("git commit -m x -- app/[id]/page.test.tsx", true),
        (
            "git add -- app/[id]/page.test.tsx && git commit -m x -- 'app/[id]/page.test.tsx'",
            true,
        ),
        ("git add -- 'app/[no]/missing.test.tsx'", false),
        ("git add -- 'app/[id]'", false),
        ("git add -- 'app/[id]/outside.tsx'", false),
        (
            "git add -- 'app/[id]/page.test.tsx' 'app/[no]/missing.test.tsx'",
            false,
        ),
    ] {
        let decision = decide(&ctx, "bash", &json!({"command": command}));
        assert_eq!(
            decision == Decision::Allow,
            allowed,
            "{command}: {decision:?}"
        );
    }
    // The same pathspec that passed the guard must stage only the literal file.
    adlc_conformance::test_env::git_in(&root, &["add", "--", "app/[id]/page.test.tsx"]).unwrap();
    assert_eq!(
        adlc_conformance::test_env::git_in(&root, &["diff", "--cached", "--name-only", "-z"])
            .unwrap(),
        "app/[id]/page.test.tsx\0"
    );
    // A nested repository is invisible to `ls-files --others`, but the shell
    // still expands an unquoted bracket to its file.
    std::fs::create_dir_all(root.join("app/i")).unwrap();
    adlc_conformance::test_env::git_in(&root.join("app/i"), &["init", "-q"]).unwrap();
    std::fs::write(root.join("app/i/page.test.tsx"), "test\n").unwrap();
    for (command, allowed) in [
        ("git add -- 'app/[id]/page.test.tsx'", true),
        ("git add -- app/[id]/page.test.tsx", false),
        ("git commit -m x -- app/[id]/page.test.tsx", false),
    ] {
        let decision = decide(&ctx, "bash", &json!({"command": command}));
        assert_eq!(
            decision == Decision::Allow,
            allowed,
            "{command}: {decision:?}"
        );
    }
    std::fs::remove_dir_all(root.join("app/i")).unwrap();
    std::fs::create_dir_all(root.join("app/d")).unwrap();
    std::fs::write(root.join(".gitignore"), "app/d/\n").unwrap();
    std::fs::write(root.join("app/d/page.test.tsx"), "test\n").unwrap();
    for command in [
        "git add -- 'app/[id]/page.test.tsx'",
        "git add -- app/[id]/page.test.tsx",
        "git commit -m x -- 'app/[id]/page.test.tsx'",
        "git add -- 'app/[id]/*.test.tsx'",
    ] {
        assert!(
            matches!(
                decide(&ctx, "bash", &json!({"command": command})),
                Decision::Deny { .. }
            ),
            "{command}"
        );
    }
    std::fs::remove_dir_all(root.join("app/d")).unwrap();
    adlc_conformance::test_env::git_in(
        &root,
        &["--literal-pathspecs", "add", "--", "app/[id]/page.test.tsx"],
    )
    .unwrap();
    adlc_conformance::test_env::git_in(&root, &["commit", "-qm", "base"]).unwrap();
    adlc_conformance::test_env::git_in(
        &root,
        &["--literal-pathspecs", "rm", "--", "app/[id]/page.test.tsx"],
    )
    .unwrap();
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command": "git commit -m x -- 'app/[id]/page.test.tsx'"})
        ),
        Decision::Allow
    );
    ctx.protected.push("app/[id]/page.test.tsx".into());
    assert!(matches!(
        decide(
            &ctx,
            "bash",
            &json!({"command": "git commit -m x -- 'app/[id]/page.test.tsx'"})
        ),
        Decision::Deny { .. }
    ));
}

#[test]
fn build_steps_accept_only_literal_scoped_forms() {
    for step in [
        "test-first",
        "base-proof",
        "build",
        "static-checks",
        "mutation",
    ] {
        let ctx = build_context(step, "/work/repo");
        let own = match step {
            "test-first" | "base-proof" => "tests/double.rs",
            "mutation" => ".adlc/changes/T-x/mutation.json",
            _ => "src/lib.rs README.md",
        };
        for command in [
            format!("git add -- {own}"),
            format!("git commit -m 'Step files' -- {own}"),
            // A command list passes when each part passes alone.
            format!("git add -- {own} && git commit -m 'Step files' -- {own}"),
            format!("git add -- {own}; true"),
        ] {
            assert_eq!(
                decide(
                    &ctx,
                    "bash",
                    &json!({"command": command, "workdir": ctx.root})
                ),
                Decision::Allow,
                "{step}: {command}"
            );
        }
        for command in [
            "git add .",
            "git add --",
            "git add -A -- tests/new.rs",
            "git add -f -- tests/new.rs",
            "git add tests/new.rs",
            "git add -- 'tests/*'",
            "git add -- 'tests/[ts]*'",
            "git add -- :/",
            "git add -- tests/../tests/new.rs",
            "git add -- 'tests/:(top)'",
            "git commit -m x",
            "git commit -m x --",
            "git commit -a -m x -- tests/new.rs",
            "git commit --amend -m x -- tests/new.rs",
            "git commit -F message -- tests/new.rs",
            "git commit --no-verify -m x -- tests/new.rs",
            "git commit -S -m x -- tests/new.rs",
            "git -C . add -- tests/new.rs",
            "X=y git add -- tests/new.rs",
            "touch tests/new.rs; git add -- tests/new.rs",
            "git add -- tests/new.rs && git commit -m \"$(cat msg)\" -- tests/new.rs",
            "git add -- tests/new.rs & git commit -m x -- tests/new.rs",
            "git add -- tests/new.rs > tests/log",
            "git add -- $VAR",
            "git add -- tests/old.rs",
            "git commit -m x -- tests/old.rs",
            "git add -- tests",
            "git commit -m x -- tests",
            "git commit -m x -- .git/config",
        ] {
            // A broad step reads an unscoped form as an unknown command, which passes the
            // broad scan. A commit of a protected file or of `.git` still denies.
            let broad = matches!(step, "build" | "static-checks");
            let guarded = command.contains("tests/old.rs")
                || command.ends_with("-- tests")
                || command.contains(".git/");
            if broad && !guarded {
                continue;
            }
            assert!(
                matches!(
                    decide(&ctx, "bash", &json!({"command": command})),
                    Decision::Deny { .. }
                ),
                "{step}: {command}"
            );
        }
        assert!(matches!(
            decide(
                &ctx,
                "bash",
                &json!({"command": format!("git add -- {own}"), "workdir": "/outside"})
            ),
            Decision::Deny { .. }
        ));
        if matches!(step, "test-first" | "base-proof" | "mutation") {
            assert!(matches!(
                decide(
                    &ctx,
                    "bash",
                    &json!({"command": "git commit -m x -- src/lib.rs"})
                ),
                Decision::Deny { .. }
            ));
        }
    }
}

#[test]
fn windows_build_commits_deny_unquoted_backslashes() {
    for step in [
        "test-first",
        "base-proof",
        "build",
        "static-checks",
        "mutation",
    ] {
        let ctx = build_context(step, "C:/work/repo");
        for command in [
            r"git add -- tests\new.rs",
            r"git commit -m m -- tests\new.rs",
            r"git add -- tests/sub\..\old.rs",
        ] {
            assert!(
                matches!(
                    decide(&ctx, "bash", &json!({"command": command})),
                    Decision::Deny { .. }
                ),
                "{step}: {command}"
            );
        }
    }
}

#[test]
fn windows_planning_commits_deny_unquoted_backslashes() {
    for step in ["plan", "questions", "plan-approval"] {
        let ctx = StepContext {
            harness: "opencode".into(),
            root: "C:/work/repo".into(),
            step: step.into(),
            may_write: vec![".adlc/changes/T-x/**".into()],
            protected: vec![".adlc/changes/T-x/ticket.json".into()],
            harness_owned: vec![],
            scratchpad: None,
        };
        for command in [
            r"git add -- .adlc/changes/T-x/..\..\..\src",
            r"git commit -m m -- .adlc/changes/T-x/..\..\..\src",
            r"git add -- .adlc/changes/T-x/sub\..\ticket.json",
        ] {
            assert!(
                matches!(
                    decide(&ctx, "bash", &json!({"command": command})),
                    Decision::Deny { .. }
                ),
                "{step}: {command}"
            );
        }
    }
}

#[test]
fn planning_commits_accept_only_literal_scoped_forms() {
    for step in ["plan", "questions", "plan-approval"] {
        let ctx = StepContext {
            harness: "opencode".into(),
            root: "/work/repo".into(),
            step: step.into(),
            may_write: vec![".adlc/changes/T-x/**".into()],
            protected: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        for command in [
            "git add -- .adlc/changes/T-x",
            "git add -- .adlc/changes/T-x/ticket.json .adlc/changes/T-x/spec.md",
            "git commit -m 'Plan files' -- .adlc/changes/T-x",
            "git commit -m 'Plan files' -- .adlc/changes/T-x/ticket.json .adlc/changes/T-x/spec.md",
            // A command list passes when each part passes alone.
            "git add -- .adlc/changes/T-x && git commit -m 'Plan files' -- .adlc/changes/T-x",
            "git add -- .adlc/changes/T-x; true",
        ] {
            assert_eq!(
                decide(&ctx, "bash", &json!({"command":command})),
                Decision::Allow,
                "{step}: {command}"
            );
        }
        for command in [
            "git add .",
            "git add --",
            "git add -- .adlc/changes/T-x/..",
            "git add -A -- .adlc/changes/T-x",
            "git add -f -- .adlc/changes/T-x",
            "git add .adlc/changes/T-x",
            "git add -- '.adlc/changes/T-x/*'",
            "git add -- '.adlc/changes/T-x/[ts]*'",
            "git add -- :/",
            "git add -- src/a.rs",
            "git commit -m x",
            "git commit -m x --",
            "git commit -a -m x -- .adlc/changes/T-x",
            "git commit --amend -m x -- .adlc/changes/T-x",
            "git commit -F message -- .adlc/changes/T-x",
            "git commit --no-verify -m x -- .adlc/changes/T-x",
            "git -C . add -- .adlc/changes/T-x",
            "X=y git add -- .adlc/changes/T-x",
            "touch .adlc/changes/T-x/a; git add -- .adlc/changes/T-x",
            "git add -- $(cat list) && true",
            "git add -- .adlc/changes/T-x > .adlc/changes/T-x/log",
            "git add -- $FOLDER",
            "git add -- '.adlc/changes/T-x/:(top)'",
        ] {
            assert!(
                matches!(
                    decide(&ctx, "bash", &json!({"command":command})),
                    Decision::Deny { .. }
                ),
                "{step}: {command}"
            );
        }
    }
}
