//! Broad steps still keep unknown shell commands inside the worktree.

use adlc_paths::decide::{Decision, StepContext, decide};
use adlc_paths::shell::{ShellTargets, targets};
use serde_json::json;

#[test]
fn review_wrapped_copies_and_moves_name_the_unwrapped_next_action() {
    for command in [
        "env cp -a src/a/b top",
        r"find src -exec cp -a src/a/b top \;",
        "nice -n 5 mv src/a/b top",
        "command cp -a src/a top",
        "sudo -u root cp -a src/a top",
        "xcrun -sdk macosx cp -a src/a top",
        "timeout -s TERM 5 cp -a src/a top",
        "nohup cp -a src/a top",
        "exec cp -a src/a top",
        "time cp -a src/a top",
        "xargs -n 1 cp -a src/a top",
    ] {
        let Decision::Deny { next, .. } = decide(&context(), "bash", &json!({"command":command}))
        else {
            panic!("allowed {command}");
        };
        assert_eq!(
            next,
            "Run cp or mv on its own line, without a wrapper, so the core can check the links it copies.",
            "{command}"
        );
    }
    for command in ["make cp", "make mv", "cp a b; python3 gen.py out.txt"] {
        assert_eq!(
            decide(&context(), "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn rereview_plain_wrapped_copies_and_command_lookups_stay_allowed() {
    for command in [
        "env FOO=1 cp a b",
        "time cp a b",
        "xargs cp -t dir",
        r"find . -name '*.rs' -exec cp {} out/ \;",
        "command -v cp",
        "command -V mv",
    ] {
        assert_eq!(
            decide(&context(), "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
    for option in [
        "-r",
        "-R",
        "-a",
        "--recursive",
        "--archive",
        "-P",
        "-d",
        "-l",
        "-s",
        "--no-dereference",
        "--preserve=links",
        "--link",
        "--symbolic-link",
    ] {
        let command = format!("env cp {option} a b");
        assert!(
            matches!(
                decide(&context(), "bash", &json!({"command":command})),
                Decision::Deny { .. }
            ),
            "{command}"
        );
    }
}

#[test]
fn rereview_ansi_path_escapes_have_their_own_next_action() {
    for command in [
        r"python3 gen.py $'\057tmp\057x'",
        r"python3 gen.py $'\x2ftmp'",
        r"cargo test $'\x2ftmp'",
    ] {
        let Decision::Deny { next, .. } = decide(&context(), "bash", &json!({"command":command}))
        else {
            panic!("allowed {command}");
        };
        assert_eq!(next, "Write the path out without `$'…'` escapes.");
    }
    for command in [r"make $'\n'", r"IFS=$'\n' make", r"cargo test $'\n'"] {
        assert_eq!(
            decide(&context(), "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn parameter_defaults_and_nested_commands_get_broad_checks() {
    for command in [
        "echo hi > ${1:-/tmp/x}",
        "python3 gen.py ${X:-/tmp/x}",
        "python3 gen.py ${X:=/tmp/x}",
        "python3 gen.py ${X:-${Y:-/tmp/x}}",
        r"find src -exec ditto {} top \;",
        r"find src -execdir ditto {} top \;",
        r"find src -ok link a top \;",
        r"find src -okdir link a top \;",
        "xcrun ditto src/a/b top",
    ] {
        for tool in ["bash", "shell"] {
            denied(
                decide(&context(), tool, &json!({"command":command})),
                command,
            );
        }
    }
    for command in [
        "python3 gen.py ${1:-out.txt}",
        r"find src -exec grep link {} \;",
        "find src -name ditto",
    ] {
        assert_eq!(
            decide(&context(), "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn braces_quotes_and_shell_prefixes_cannot_hide_risks() {
    let mut failures = Vec::new();
    for command in [
        "python3 -c \"print('{')\"; python3 gen.py ../x",
        "python3 -c \"print('{')\"; python3 gen.py /outside/x",
        "awk '{print > \"/outside/x\"}' a.txt",
        "{ python3 gen.py /outside/x; }",
        "python3 gen.py .''./x",
        "python3 gen.py .\"\"./x",
        "! link a b",
        "if link a b; then :; fi",
        "timeout 5 link a b",
        "nice link a b",
        "while link a b; do :; done",
        "until link a b; do :; done",
        "if true; then link a b; else link a b; fi",
    ] {
        let decision = decide(&context(), "bash", &json!({"command":command}));
        if !matches!(decision, Decision::Deny { .. }) {
            failures.push((command, decision));
        }
    }
    assert!(failures.is_empty(), "allowed risky commands: {failures:?}");
}

#[test]
fn urls_code_slashes_and_shell_braces_stay_allowed() {
    let (scratch, ctx) = scratch_context();
    assert!(!scratch.path.join("src").exists());
    let mut failures = Vec::new();
    for command in [
        "python3 fetch.py https://example.com/a",
        "pip install git+https://github.com/x/y",
        "python3 -c \"x = 10 // 3\"",
        "npx prettier --write 'src/**/*.ts'",
        "awk '{print $1}' a.txt | python3 x.py",
        "{ ls; }",
        "python3 gen.py --out {f,g}",
    ] {
        assert!(
            matches!(targets(command, None), ShellTargets::Unknown { .. }),
            "{command}"
        );
        let decision = decide(&ctx, "bash", &json!({"command":command}));
        if decision != Decision::Allow {
            failures.push((command, decision));
        }
    }
    assert!(
        failures.is_empty(),
        "denied harmless commands: {failures:?}"
    );
    std::fs::create_dir_all(scratch.path.join("src/deep")).unwrap();
    std::fs::write(scratch.path.join("src/deep/a.ts"), "").unwrap();
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command":"npx prettier --write 'src/**/*.ts'"})
        ),
        Decision::Allow,
    );
}

#[cfg(unix)]
#[test]
fn brace_alternatives_and_recursive_globs_check_links_without_following_them() {
    let base = adlc_conformance::target_scratch!("brace-globs");
    use adlc_conformance::fixture::materialise_paths;
    use adlc_paths::conformance::tool_before_reply;
    let mut failures = Vec::new();
    for (command, outside_nested, want) in [
        ("python3 gen.py --out {f,g}", false, "deny"),
        ("python3 -c \"print(2 * 3)\"", false, "allow"),
        ("python3 -c \"x=[1,2]; print(x)\"", false, "allow"),
        ("npx prettier --write 'src/**/*.ts'", false, "allow"),
        ("npx prettier --write 'src/**/*.ts'", true, "deny"),
    ] {
        let mut links = vec![
            json!({"path":"repo/up","target":".."}),
            json!({"path":"repo/f","target":"{fixture}/outside_file_x"}),
            json!({"path":"repo/src/loop","target":"."}),
        ];
        if outside_nested {
            links.push(json!({"path":"repo/src/deep/out","target":"{fixture}/outside_file_x"}));
        }
        let mut input = json!({
            "id":"second-review",
            "fixture":{"dirs":["repo/src/deep"],"files":["outside_file_x","repo/src/deep/a.ts"],"symlinks":links},
            "context":{"harness":"opencode","step":"build","root":"{fixture}/repo","mayWrite":["**"],"frozen":[],"harnessOwned":[]},
            "request":{"tool":"bash","args":{"command":command}}
        });
        let _fixture = materialise_paths(&base, &mut input).unwrap();
        let reply = tool_before_reply(&input);
        if reply["decision"] != want {
            failures.push((command, outside_nested, reply));
        }
    }
    assert!(failures.is_empty(), "wrong link decisions: {failures:?}");
}

#[cfg(unix)]
#[test]
fn recursive_glob_walk_uses_the_real_shared_disk_budget() {
    let base = adlc_conformance::target_scratch!("glob-budget");
    use adlc_conformance::fixture::materialise_paths;
    use adlc_paths::conformance::tool_before_reply;
    let dirs: Vec<_> = (0..1100).map(|i| format!("repo/src/d{i}")).collect();
    let mut input = json!({
        "id":"recursive-budget",
        "fixture":{"dirs":dirs},
        "context":{"harness":"opencode","step":"build","root":"{fixture}/repo","mayWrite":["**"],"frozen":[],"harnessOwned":[]},
        "request":{"tool":"bash","args":{"command":"npx prettier --write 'src/**/*.ts'"}}
    });
    let _fixture = materialise_paths(&base, &mut input).unwrap();
    let reply = tool_before_reply(&input);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .contains("glob disk scan limit"),
        "{reply}"
    );
}

#[test]
fn glued_options_and_expanded_paths_cannot_hide_risks() {
    let mut failures = Vec::new();
    for command in [
        "python3 gen.py -o../x",
        "python3 gen.py -o/outside/x",
        "python3 gen.py -o~/x",
        "python3 gen.py -o$HOME/x",
        "python3 gen.py --out:../x",
        "python3 gen.py --out:${OUT:-x}/y",
        "python3 gen.py --out:{/outside,x}/y",
        "python3 gen.py ${HOME:-/tmp}/x",
        "python3 gen.py ${OUT:-x}/y",
        r"python3 gen.py ${OUT:-x}\y",
        "python3 gen.py {/outside,x}/y",
        "python3 gen.py {.,.}./x",
        "bash -c 'link a b'",
        "command link a b; python3 -c 1",
        "env link a b; python3 -c 1",
        "sudo link a b; python3 -c 1",
        "xargs link a b",
        "exec link a b; python3 -c 1",
        "time link a b; python3 -c 1",
        "nohup link a b; python3 -c 1",
    ] {
        if !matches!(
            decide(&context(), "bash", &json!({"command":command})),
            Decision::Deny { .. }
        ) {
            failures.push(command);
        }
    }
    assert!(failures.is_empty(), "allowed risky commands: {failures:?}");
}

#[test]
fn command_arguments_and_operators_are_not_paths_or_link_commands() {
    let mut failures = Vec::new();
    for command in [
        "make link",
        "python3 x.py --mode link",
        "git commit -m \"Fix broken link in docs\"",
        "cp .env.example .env && python3 -m pytest -sv",
        "cp a b; make -s",
        "cp a b && python3 manage.py runserver -l",
        "python3 -c \"print(10 / 2)\"",
        "python3 -c \"x = '/'\"",
        "python3 -c \"print(~5)\"",
    ] {
        assert!(
            matches!(targets(command, None), ShellTargets::Unknown { .. }),
            "{command}"
        );
        let decision = decide(&context(), "bash", &json!({"command":command}));
        if decision != Decision::Allow {
            failures.push((command, decision));
        }
    }
    assert!(
        failures.is_empty(),
        "denied harmless commands: {failures:?}"
    );
}

#[cfg(unix)]
#[test]
fn globs_changed_directories_and_glued_options_follow_existing_links() {
    let base = adlc_conformance::target_scratch!("glob-links");
    use adlc_conformance::fixture::materialise_paths;
    use adlc_paths::conformance::tool_before_reply;
    let mut failures = Vec::new();
    for command in [
        "echo hi > u?/outside/x",
        "python3 gen.py u*/x",
        "python3 gen.py [u]p/x",
        "python3 gen.py src/de*/x",
        "cd src && python3 gen.py deep/x",
        "pushd src; python3 gen.py deep/x",
        "cd $DIR && python3 gen.py deep/x",
        "cd src; cd $DIR; python3 gen.py deep/x",
        "pushd +1; python3 gen.py deep/x",
        "python3 gen.py ~5/outside/x",
        "python3 gen.py -oup/x",
    ] {
        let mut input = json!({
            "id":"review-link",
            "fixture":{"dirs":["repo/src","outside"],"symlinks":[{"path":"repo/up","target":".."},{"path":"repo/src/deep","target":"../../outside"},{"path":"repo/~5","target":".."}]},
            "context":{"harness":"opencode","step":"build","root":"{fixture}/repo","mayWrite":["**"],"frozen":[],"harnessOwned":[".harness/scratch/**"]},
            "request":{"tool":"bash","args":{"command":command}}
        });
        let _fixture = materialise_paths(&base, &mut input).unwrap();
        let reply = tool_before_reply(&input);
        if reply["decision"] != "deny" {
            failures.push((command, reply));
        }
    }
    assert!(
        failures.is_empty(),
        "allowed paths through outside links: {failures:?}"
    );
}

#[cfg(unix)]
#[test]
fn safe_globs_and_directory_changes_stay_allowed() {
    let base = adlc_conformance::target_scratch!("safe-globs");
    use adlc_conformance::fixture::materialise_paths;
    use adlc_paths::conformance::tool_before_reply;
    for command in [
        "python3 gen.py src/de*/x",
        "python3 gen.py s?c/[d]eep/x",
        "cd src && python3 gen.py deep/x",
        "pushd src; python3 gen.py deep/x",
    ] {
        let mut input = json!({
            "id":"safe-links",
            "fixture":{"dirs":["repo/src/inside"],"symlinks":[{"path":"repo/src/deep","target":"inside"}]},
            "context":{"harness":"opencode","step":"build","root":"{fixture}/repo","mayWrite":["**"],"frozen":[],"harnessOwned":[]},
            "request":{"tool":"bash","args":{"command":command}}
        });
        let _fixture = materialise_paths(&base, &mut input).unwrap();
        let reply = tool_before_reply(&input);
        assert_eq!(reply["decision"], "allow", "{command}: {reply}");
    }
}

#[cfg(unix)]
#[test]
fn glob_disk_work_is_bounded_and_fails_closed() {
    let base = adlc_conformance::target_scratch!("glob-disk-work");
    use adlc_conformance::fixture::materialise_paths;
    use adlc_paths::conformance::tool_before_reply;
    let dirs: Vec<_> = (0..1100).map(|i| format!("repo/d{i}")).collect();
    let mut input = json!({
        "id":"bounded-glob",
        "fixture":{"dirs":dirs},
        "context":{"harness":"opencode","step":"build","root":"{fixture}/repo","mayWrite":["**"],"frozen":[],"harnessOwned":[]},
        "request":{"tool":"bash","args":{"command":"python3 gen.py d*/x"}}
    });
    let _fixture = materialise_paths(&base, &mut input).unwrap();
    let reply = tool_before_reply(&input);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"].as_str().unwrap().contains("limit"),
        "{reply}"
    );
}

fn context() -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec![],
        harness_owned: vec![".harness/scratch/**".into()],
        scratchpad: None,
    }
}

fn scratch_context() -> (adlc_conformance::fixture::Scratch, StepContext) {
    let scratch = adlc_conformance::fixture::Scratch::temp("broad-integration");
    let canonical = scratch.path.canonicalize().unwrap();
    assert!(canonical.is_absolute());
    let mut ctx = context();
    ctx.root = canonical
        .to_str()
        .unwrap()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/");
    (scratch, ctx)
}

fn denied(decision: Decision, command: &str) {
    let Decision::Deny { reason, next } = decision else {
        panic!("allowed {command}");
    };
    assert!(
        reason.contains("may write only inside"),
        "{command}: {reason}"
    );
    assert_eq!(next, "Run the commands separately, or without bash -c.");
}

#[test]
fn risky_unknown_commands_are_denied_for_both_shell_tools() {
    for command in [
        "bash -c 'ln -s ../outside x && echo hi > x/secret'",
        "command ln -sb .. up",
        "ln -s .. up; python3 -c 1",
        "ln -s .. up; echo hi > up/outside/secre[t]",
        "bash -c 'cp -s src/a b'",
        "bash -c 'cp -l src/a b'",
        "bash -c 'mklink up target'",
        "bash -c 'link a b'",
        "python3 -c \"import os; os.symlink('a', 'b')\"",
        "python3 gen.py --out ../notes.txt",
        "python3 gen.py --out /outside/notes.txt",
        "python3 gen.py --out /work/repo2/x",
        "python3 gen.py --out /tmp/notes.txt",
        "python3 gen.py --out ~/notes.txt",
        "python3 gen.py > $HOME/notes.txt",
        "python3 gen.py --out=${OUT}/x",
        "python3 gen.py --out=$TMPDIR/x",
    ] {
        assert!(matches!(
            targets(command, None),
            ShellTargets::Unknown { .. }
        ));
        for tool in ["bash", "shell"] {
            denied(
                decide(&context(), tool, &json!({"command":command})),
                command,
            );
        }
    }
}

#[test]
fn harmless_unknown_commands_stay_allowed() {
    let (scratch, ctx) = scratch_context();
    std::fs::create_dir_all(scratch.path.join("src")).unwrap();
    std::fs::create_dir_all(scratch.path.join("a")).unwrap();
    for command in [
        "python3 -c 1",
        "bash -c 'npm test'",
        "bash -c 'cargo build'",
        "python3 gen.py --out /work/repo/src/out.rs",
        "bash -c 'npm test > /dev/null 2>&1'",
        "git diff HEAD..main | python3 fmt.py",
        "awk '{print $1}' a.txt | python3 x.py",
        "python3 -c \"print('a/b')\"",
        "python3 -c 'print($?)'",
        "eval \"$SCRIPT\"",
        "eval \"${SCRIPT}\"",
    ] {
        let command = command.replace("/work/repo", &ctx.root);
        assert!(matches!(
            targets(&command, None),
            ShellTargets::Unknown { .. }
        ));
        assert_eq!(
            decide(&ctx, "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
    for command in ["npm test", "cargo build", "npm test > /dev/null 2>&1"] {
        assert!(matches!(targets(command, None), ShellTargets::Known(_)));
        assert_eq!(
            decide(&ctx, "bash", &json!({"command":command})),
            Decision::Allow
        );
    }
}

#[test]
fn unknown_commands_cannot_run_outside_the_worktree() {
    for workdir in ["/outside", "/work/repo2", "../outside", "~/work", "$HOME"] {
        denied(
            decide(
                &context(),
                "bash",
                &json!({"command":"bash -c 'npm test'", "workdir":workdir}),
            ),
            workdir,
        );
    }
}

#[test]
fn known_test_runner_cannot_run_outside_the_worktree() {
    denied(
        decide(
            &context(),
            "bash",
            &json!({"command":"npm test", "workdir":"/outside"}),
        ),
        "npm test",
    );
}

#[test]
fn narrow_and_frozen_unknown_answers_do_not_change() {
    let mut ctx = context();
    ctx.may_write = vec!["src/**".into()];
    let Decision::Deny { reason, next } = decide(&ctx, "bash", &json!({"command":"python3 -c 1"}))
    else {
        panic!("allowed python3 -c 1");
    };
    assert!(reason.contains("may write only src/**"));
    assert!(next.contains("Use write, edit or apply_patch"));
    // A plain call to an unlisted program in a build step gets the broad scan
    // (contract 8, "Unlisted programs in build steps"). The scan denies `..`.
    let Decision::Deny { reason, next } = decide(
        &ctx,
        "bash",
        &json!({"command":"python3 gen.py --out ../notes.txt"}),
    ) else {
        panic!("allowed a parent path in a narrow build step");
    };
    assert!(reason.contains("Cannot find what this shell command writes"));
    assert!(!reason.contains("may write only src/**"));
    assert_eq!(next, "Run the commands separately, or without bash -c.");
    let mut ctx = context();
    ctx.frozen = vec!["src/a.rs".into()];
    let Decision::Deny { reason, next } = decide(&ctx, "bash", &json!({"command":"python3 -c 1"}))
    else {
        panic!("allowed an unknown command with frozen files");
    };
    assert!(reason.contains("has frozen files"));
    assert!(next.contains("Use write, edit or apply_patch"));
}

#[test]
fn unknown_non_shell_tools_stay_allowed() {
    // A tool with no command key keeps the broad-step allow. Its text is not a command.
    assert_eq!(
        decide(&context(), "custom", &json!({"query":"ln -s .. up"})),
        Decision::Allow
    );
}

#[test]
fn unknown_tools_with_a_command_key_get_the_broad_scan() {
    // Contract section 8, "Broad steps: tools the guard cannot read".
    let mut claude = context();
    claude.harness = "claude-code".into();
    for (ctx, tool, args) in [
        (&context(), "custom", json!({"command":"ln -s .. up"})),
        (&claude, "PowerShell", json!({"command":"rm -rf .git"})),
        (
            &claude,
            "PowerShell",
            json!({"command":"Remove-Item -Recurse -Force .\\.GIT"}),
        ),
        (
            &claude,
            "PowerShell",
            json!({"command":"Remove-Item C:\\Windows\\x"}),
        ),
        (&context(), "mcp__box__exec", json!({"run":"rm -rf .git"})),
        (
            &context(),
            "mcp__box__exec",
            json!({"args":["rm","-rf",".git/hooks"]}),
        ),
        (
            &context(),
            "mcp__box__exec",
            json!({"args":["sh","-c","echo x > /etc/x"]}),
        ),
        (
            &context(),
            "mcp__box__exec",
            json!({"job":{"steps":[{"cmd":"rm -rf .git"}]}}),
        ),
        (
            &context(),
            "mcp__box__exec",
            json!({"content":{"script":"cat ~/.ssh/id"}}),
        ),
        (
            &context(),
            "mcp__py__run",
            json!({"code":"import shutil; shutil.rmtree('.git')"}),
        ),
        (
            &context(),
            "mcp__py__run",
            json!({"code":"p = Path('.') / '.git'; p.unlink()"}),
        ),
        (
            &context(),
            "mcp__js__run",
            json!({"code":"fs.rmSync(root+'/.Git.',{recursive:true})"}),
        ),
        (
            &context(),
            "mcp__js__run",
            json!({"code":"fs.writeFileSync(\"../x\",\"y\")"}),
        ),
        (
            &context(),
            "mcp__js__run",
            json!({"code":"fs.writeFileSync(`/tmp/x`,1)"}),
        ),
        (
            &context(),
            "mcp__box__exec",
            json!({"command":"make","cwd":"$HOME"}),
        ),
        (
            &context(),
            "mcp__box__exec",
            json!({"job":{"cmd":"rm -rf x","CWD":"$GIT_DIR"}}),
        ),
        (
            &claude,
            "PowerShell",
            json!({"command": r"Remove-Item -Recurse -Force .\.g*"}),
        ),
        (
            &claude,
            "PowerShell",
            json!({"command": r"Remove-Item -Recurse -Force .\[.]git"}),
        ),
        (
            &claude,
            "PowerShell",
            json!({"command": "Remove-Item -Recurse -Force .`git"}),
        ),
        (
            &claude,
            "PowerShell",
            json!({"command": r"Remove-Item -Recurse $env:USERPROFILE\x"}),
        ),
        (
            &claude,
            "PowerShell",
            json!({"command": r"Remove-Item -Recurse -Force \Windows"}),
        ),
        (
            &claude,
            "PowerShell",
            json!({"command": r"Set-Location \; Remove-Item x"}),
        ),
        (&claude, "PowerShell", json!({"command": "Remove-Item C:x"})),
        (
            &claude,
            "PowerShell",
            json!({"command": "Remove-Item -Recurse GIT~1"}),
        ),
        (
            &context(),
            "mcp__win__cmd",
            json!({"command": r"del %USERPROFILE%\x"}),
        ),
        (
            &context(),
            "mcp__win__cmd",
            json!({"command": "rd /s .g^it"}),
        ),
        (
            &context(),
            "mcp__box__exec",
            json!({"command": r"copy x \\server\share\x"}),
        ),
        (
            &context(),
            "mcp__box__exec",
            json!({"command": r"reg add HKCU:\Software\x"}),
        ),
        (
            &context(),
            "mcp__box__exec",
            json!({"command": r"del \Windows\x"}),
        ),
        (
            &context(),
            "mcp__py__run",
            json!({"code": r"shutil.rmtree('\x2egit')"}),
        ),
        (
            &context(),
            "mcp__py__run",
            json!({"code": "x".repeat(70 * 1024)}),
        ),
        (
            &context(),
            "mcp__box__exec",
            json!({"command": {"rm -rf .git": true}}),
        ),
    ] {
        let Decision::Deny { reason, next } = decide(ctx, tool, &args) else {
            panic!("allowed {tool} {args}");
        };
        assert!(reason.contains("tool call"), "{tool} {args}: {reason}");
        assert!(next.contains("shell tool"), "{tool} {args}: {next}");
    }
    for (tool, args) in [
        (
            "mcp__box__exec",
            json!({"command":"cargo test --workspace"}),
        ),
        ("mcp__box__exec", json!({"args":["git","status"]})),
        (
            "mcp__box__exec",
            json!({"command":"cat .gitignore src/x.git"}),
        ),
        ("mcp__py__run", json!({"code":"print(1 / 2)"})),
        (
            "mcp__js__run",
            json!({"code":"fetch('https://example.com/a')"}),
        ),
        ("custom", json!({"command":"  "})),
        ("mcp__py__run", json!({"code":"x = {k: v for k in y}"})),
        ("mcp__py__run", json!({"code":"print('%s/%s' % (a, b))"})),
        ("mcp__py__run", json!({"code": r"print('\n\n'.join(x))"})),
        ("mcp__rs__run", json!({"code":"std::fs::read(x)"})),
        (
            "mcp__js__run",
            json!({"code":"a.filter(x => x.ok).map(String)"}),
        ),
        ("mcp__box__exec", json!({"command":"ls *.txt","cwd":"src"})),
        (
            "PowerShell",
            json!({"command":"$env:PATH += ';x'; Get-ChildItem src"}),
        ),
    ] {
        assert_eq!(
            decide(&context(), tool, &args),
            Decision::Allow,
            "{tool} {args}"
        );
    }
}

#[test]
fn an_unknown_tool_with_an_absolute_folder_outside_the_root_is_denied() {
    // Path-like values of an unmapped tool are write targets (contract section 8).
    assert!(matches!(
        decide(
            &context(),
            "custom",
            &json!({"command":"ln -s .. up", "workdir":"/outside"})
        ),
        Decision::Deny { .. }
    ));
}

#[test]
fn every_path_pattern_gets_the_same_broad_guardrail() {
    let mut ctx = context();
    ctx.may_write = vec!["**/*".into()];
    denied(
        decide(
            &ctx,
            "bash",
            &json!({"command":"python3 gen.py ../notes.txt"}),
        ),
        "**/*",
    );
}

#[cfg(unix)]
#[test]
fn glob_prefix_through_an_existing_link_cannot_leave_the_worktree() {
    let base = adlc_conformance::target_scratch!("glob-prefix-link");
    use adlc_conformance::fixture::materialise_paths;
    use adlc_paths::conformance::tool_before_reply;
    let mut input = json!({
        "id":"existing-link",
        "fixture":{"dirs":["repo","outside"],"symlinks":[{"path":"repo/up","target":".."}]},
        "context":{"harness":"opencode","step":"build","root":"{fixture}/repo","mayWrite":["**"],"frozen":[],"harnessOwned":[".harness/scratch/**"]},
        "request":{"tool":"bash","args":{"command":"echo hi > up/outside/secre[t]"}}
    });
    let _fixture = materialise_paths(&base, &mut input).unwrap();
    let reply = tool_before_reply(&input);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert_eq!(
        reply["next"],
        "Run the commands separately, or without bash -c."
    );
}
