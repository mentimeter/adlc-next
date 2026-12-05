//! Which tool arguments are paths, and the decisions that follow from them.

use adlc_paths::decide::{Decision, StepContext, decide, is_narrow};
use adlc_paths::tools::{Access, Target, classify};
use serde_json::{Value, json};

fn target(raw: &str) -> Target {
    Target {
        raw: raw.to_string(),
        cwd: None,
    }
}

fn writes(tool: &str, args: Value) -> Vec<String> {
    match classify("opencode", tool, &args) {
        Access::Write(list) => list.into_iter().map(|t| t.raw).collect(),
        other => panic!("{tool}: expected a write, got {other:?}"),
    }
}

fn is_read(tool: &str, args: Value) -> bool {
    classify("opencode", tool, &args) == Access::Read
}

#[test]
fn plain_text_stop_denials_name_stopping_not_approval() {
    let ctx = StepContext {
        harness: "opencode".into(),
        root: "/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    };
    let mut failures = Vec::new();
    for command in [
        "adlc-next stop",
        "sh -c 'env -i adlc-next stop'",
        "x=stop; adlc-next $x",
        "pwsh -c 'adlc-next stop'",
        "perl -e 'system(\"adlc-next stop\")'",
        "node -e 'require(\"child_process\").execSync(\"adlc-next stop\")'",
        "python -c 'import os; os.system(\"adlc-next stop\")'",
        "python -c 'import subprocess; subprocess.run([\"adlc-next\",\"stop\"])'",
        "node -e 'require(\"child_process\").execFileSync(\"adlc-next\",[\"stop\"])'",
        "perl -e 'system(\"adlc-next\",\"stop\")'",
        "python -c 'import os; os.system(\"adlc-next\" + \" stop\")'",
        "python -c 'import os; os.system(\"adlc-next --run T stop\")'",
        "python -c 'import os; os.system(\"adlc-next.exe stop\")'",
        "$(which adlc-next) stop",
        "$(echo adlc-next) stop",
        "`which adlc-next` stop",
        "X=$(which adlc-next); $X stop",
        "adlc-next $(echo stop)",
    ] {
        let decision = decide(&ctx, "bash", &json!({"command":command}));
        let (expected_reason, expected_next) = if command == "x=stop; adlc-next $x" {
            (
                "Cannot establish that this adlc-next command avoids a reserved action.",
                "Write the verb and reserved arguments literally. For an owner decision, use the `confirm` action with the appropriate kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`.",
            )
        } else {
            (
                "Stopping a run is reserved for the person.",
                "Ask the owner to use the `confirm` action with kind `stop` to stop the run.",
            )
        };
        match decision {
            Decision::Deny { reason, next }
                if reason == expected_reason && next == expected_next => {}
            other => failures.push(format!("{command}: {other:?}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn under_claude_code_a_core_update_denial_names_only_routes_that_exist() {
    let ctx = StepContext {
        harness: "claude-code".into(),
        root: "/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    };
    let mut failures = Vec::new();
    for (command, expected_reason) in [
        (
            "adlc-next update",
            "Updating adlc-next is reserved for the owner.",
        ),
        (
            "adlc-next update main",
            "Updating adlc-next is reserved for the owner.",
        ),
        (
            "sh -c 'adlc-next update v1.2.3'",
            "Updating adlc-next is reserved for the owner.",
        ),
        (
            "cargo install --locked --git https://github.com/mentimeter/adlc-next adlc-core",
            "Updating adlc-next is reserved for the owner.",
        ),
    ] {
        match decide(&ctx, "bash", &json!({"command": command})) {
            // Claude Code's tool has no `confirm` action, so the page is not a route.
            Decision::Deny { reason, next }
                if reason == expected_reason
                    && next.contains("The adlc_next tool has no confirm action")
                    && next.contains("`adlc-next update` in their own terminal")
                    && next.contains("For a release build in a run")
                    && next.contains("`adlc-next update --remote`")
                    && next.contains("`updateElsewhere`")
                    && next.contains("a new session in an environment that builds from main")
                    && !next.contains("kind `update-core`")
                    && !next.contains("core's page") => {}
            other => failures.push(format!("{command}: {other:?}")),
        }
    }
    // The unreadable form carries the same routes.
    match adlc_paths::decide::core_update_denial(
        adlc_paths::shell::CoreUpdateDenial::Unreadable,
        "claude-code",
    ) {
        Decision::Deny { reason, next }
            if reason == "Cannot establish that this command does not update adlc-next."
                && next.contains("`adlc-next update --remote`")
                && next.contains("a new session in an environment that builds from main")
                && !next.contains("kind `update-core`") => {}
        other => failures.push(format!("unreadable: {other:?}")),
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_agent_update_of_the_core_is_reserved_for_the_owner() {
    let ctx = StepContext {
        harness: "opencode".into(),
        root: "/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    };
    let mut failures = Vec::new();
    for command in [
        "adlc-next update main",
        "adlc-next update vnext",
        "adlc-next update v1.0 main",
        "adlc-next --run T update some-branch",
        "sh -c 'adlc-next update main'",
        "env -i adlc-next update main",
        "perl -e 'system(\"adlc-next\",\"update\",\"main\")'",
        "node -e 'require(\"child_process\").execFileSync(\"adlc-next\",[\"update\",\"main\"])'",
        // A release update replaces the core too.
        "adlc-next update",
        "adlc-next update v0.1.0-alpha.6",
        "/usr/local/bin/adlc-next update v1.2.3",
        "adlc-next --session s update v1.2.3",
        "bash -lc 'adlc-next update'",
        "timeout 60 adlc-next update v1.2.3",
        "nohup adlc-next update v1.2.3 &",
        "python3 -c 'import subprocess; subprocess.run([\"adlc-next\", \"update\"])'",
        "true && adlc-next update v1.2.3",
        // Package managers can put another core in place.
        "cargo install --locked --git https://github.com/mentimeter/adlc-next adlc-core",
        "cargo install --path crates/adlc-core --force",
        "npm install -g @mentimeter/adlc-next@next",
        "npm i -g @mentimeter/adlc-next",
        "pnpm add -g @mentimeter/adlc-next",
        "npx @mentimeter/adlc-next update v1.2.3",
        "npm exec -- adlc-next update",
    ] {
        match decide(&ctx, "bash", &json!({"command": command})) {
            Decision::Deny { reason, next }
                if reason == "Updating adlc-next is reserved for the owner."
                    && next.contains("kind `update-core`")
                    && next.contains("`adlc-next update` in their terminal") => {}
            other => failures.push(format!("{command}: {other:?}")),
        }
    }
    for command in [
        "adlc-next update --help",
        "adlc-next help update",
        "adlc-next answer handover-build update",
        "cargo install ripgrep",
        "npm install -g typescript",
    ] {
        if let Decision::Deny { reason, .. } = decide(&ctx, "bash", &json!({"command": command})) {
            failures.push(format!("{command}: denied: {reason}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn core_updates_are_denied_without_a_run() {
    use adlc_paths::shell::{CoreUpdateDenial, core_update_denial};
    let mut failures = Vec::new();
    for (command, expected) in [
        ("adlc-next update", Some(CoreUpdateDenial::Update)),
        ("adlc-next update v1.2.3", Some(CoreUpdateDenial::Update)),
        ("adlc-next update main", Some(CoreUpdateDenial::Update)),
        (
            "sh -c 'adlc-next update main'",
            Some(CoreUpdateDenial::Update),
        ),
        (
            "env FOO=1 adlc-next update v1.2.3",
            Some(CoreUpdateDenial::Update),
        ),
        (
            "ruby -e 'system(%q(adlc-next update))'",
            Some(CoreUpdateDenial::Update),
        ),
        ("cargo install adlc-core", Some(CoreUpdateDenial::Update)),
        (
            "npm install --global @mentimeter/adlc-next",
            Some(CoreUpdateDenial::Update),
        ),
        ("adlc-next $VERB v1.2.3", Some(CoreUpdateDenial::Unreadable)),
        (
            "echo v1.2.3 | xargs adlc-next update",
            Some(CoreUpdateDenial::Unreadable),
        ),
        (
            "bun add -g @mentimeter/adlc-next",
            Some(CoreUpdateDenial::Update),
        ),
        (
            "yes | script -qc '/tmp/t update main' /dev/null",
            Some(CoreUpdateDenial::Update),
        ),
        (
            "p=adlc; script -qc \"${p}-next update\" /dev/null",
            Some(CoreUpdateDenial::Update),
        ),
        (
            "unbuffer -p /tmp/t update v1.2.3",
            Some(CoreUpdateDenial::Update),
        ),
        (
            "tmux new -d '/tmp/t update'",
            Some(CoreUpdateDenial::Update),
        ),
        ("git commit -m 'update the script docs'", None),
        (
            "python3 -c 'import pty; pty.spawn([\"/tmp/t\", \"update\"])'",
            Some(CoreUpdateDenial::Update),
        ),
        (
            "expect -c 'spawn /tmp/t update v1.2.3; send y\\r; interact'",
            Some(CoreUpdateDenial::Update),
        ),
        (
            "socat - EXEC:'/tmp/t update',pty",
            Some(CoreUpdateDenial::Update),
        ),
        (
            "env -i script -qc '/tmp/t update' /dev/null",
            Some(CoreUpdateDenial::Update),
        ),
        // A literal verb other than `update` cannot become an update through its arguments.
        ("adlc-next start \"$(cat request.txt)\"", None),
        ("adlc-next start $X", None),
        ("adlc-next update $X", Some(CoreUpdateDenial::Update)),
        (
            "adlc-next update \"$(cat x)\"",
            Some(CoreUpdateDenial::Unreadable),
        ),
        (
            "adlc-next start \"$(adlc-next update)\"",
            Some(CoreUpdateDenial::Unreadable),
        ),
        (
            "adlc-next \"$(cat verb.txt)\" x",
            Some(CoreUpdateDenial::Unreadable),
        ),
        (
            "adlc-next --run \"$R\" update",
            Some(CoreUpdateDenial::Unreadable),
        ),
        ("adlc-next update --help", None),
        ("adlc-next help update", None),
        ("adlc-next status", None),
        ("adlc-next --version", None),
        ("git pull && cargo build", None),
        ("echo update the docs", None),
    ] {
        let actual = core_update_denial(command);
        if actual != expected {
            failures.push(format!("{command}: {actual:?}, expected {expected:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_hidden_completion_verb_is_not_an_agent_verb() {
    let mut failures = Vec::new();
    for step in ["plan", "build"] {
        let ctx = StepContext {
            harness: "opencode".into(),
            root: "/repo".into(),
            step: step.into(),
            may_write: vec!["**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        for command in [
            "adlc-next __complete answer ''",
            "adlc-next __complete",
            "adlc-next --run T __complete done --step ''",
            "sh -c 'adlc-next __complete answer \"\"'",
            "python3 -c 'import subprocess; subprocess.run([\"adlc-next\",\"__complete\",\"answer\"])'",
        ] {
            match decide(&ctx, "bash", &json!({"command": command})) {
                Decision::Deny { reason, next }
                    if reason
                        == "`adlc-next __complete` is for shell completion, not for the agent."
                        && next == "Use adlc-next status or next to read the run." => {}
                other => failures.push(format!("{step}: {command}: {other:?}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_mcp_server_verb_is_not_an_agent_verb() {
    let mut failures = Vec::new();
    for step in ["plan", "build"] {
        let ctx = StepContext {
            harness: "claude-code".into(),
            root: "/repo".into(),
            step: step.into(),
            may_write: vec!["**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        for command in [
            "adlc-next mcp",
            "adlc-next --session other mcp",
            "printf '%s\\n' '{\"jsonrpc\":\"2.0\"}' | adlc-next mcp",
            "sh -c 'adlc-next mcp < requests.jsonl'",
            "env adlc-next mcp",
            "python3 -c 'import subprocess; subprocess.run([\"adlc-next\",\"mcp\"])'",
        ] {
            match decide(&ctx, "bash", &json!({"command": command})) {
                Decision::Deny { reason, next }
                    if reason
                        == "`adlc-next mcp` is the MCP server that Claude Code starts, not an agent command."
                        && next.contains("adlc_next tool") => {}
                other => failures.push(format!("{step}: {command}: {other:?}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn planning_shell_requires_read_only_programs_in_every_command() {
    for step in ["questions", "plan-approval"] {
        let ctx = StepContext {
            harness: "opencode".into(),
            root: "/repo".into(),
            step: step.into(),
            may_write: vec![".adlc/changes/T-x/**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        for command in [
            "pytest .adlc/changes/T-x/t.py",
            "cargo run --manifest-path .adlc/changes/T-x/Cargo.toml",
            "cargo test",
            "npm run x",
            "npm test",
            "go test ./...",
            "cargo run -- approve",
            ".adlc/changes/T-x/runner",
            "./cat .adlc/changes/T-x/spec.md",
            "cat .adlc/changes/T-x/spec.md && cargo test",
            "git diff | pytest",
            "sh -c 'cat spec.md'",
            "git diff && git worktree prune",
            "cat .adlc/changes/T-x/spec.md && git worktree add other",
            "X=1 cat spec.md",
            "X='1' cat spec.md",
            "X=\"1\" cat spec.md",
            "cat spec.md; PATH=.adlc/changes/T-x cat spec.md",
        ] {
            assert!(
                matches!(
                    decide(&ctx, "bash", &json!({"command":command})),
                    Decision::Deny { .. }
                ),
                "{step}: {command}"
            );
        }
        for command in [
            "cat .adlc/changes/T-x/spec.md",
            "/usr/bin/cat .adlc/changes/T-x/spec.md",
            "printf 'pytest cargo npm go'",
            "git diff",
            "cat .adlc/changes/T-x/spec.md && git diff",
        ] {
            assert_eq!(
                decide(&ctx, "shell", &json!({"command":command})),
                Decision::Allow,
                "{step}: {command}"
            );
        }
    }
}

#[test]
fn planning_shell_requires_repository_root_workdir() {
    for step in ["questions", "plan-approval"] {
        let ctx = StepContext {
            harness: "opencode".into(),
            root: "/repo".into(),
            step: step.into(),
            may_write: vec![".adlc/changes/T-x/**".into()],
            frozen: vec![],
            harness_owned: vec![],
            scratchpad: None,
        };
        for workdir in [
            json!(".adlc/changes/T-x/sub"),
            json!("/repo/.adlc/changes/T-x"),
            json!("/outside"),
            json!("~"),
            json!(42),
        ] {
            assert!(
                matches!(
                    decide(
                        &ctx,
                        "bash",
                        &json!({"command":"cat spec.md", "workdir":workdir})
                    ),
                    Decision::Deny { .. }
                ),
                "{step}: {workdir}"
            );
        }
        for workdir in [
            json!(null),
            json!(""),
            json!("."),
            json!("/repo"),
            json!("/repo/."),
        ] {
            assert_eq!(
                decide(
                    &ctx,
                    "bash",
                    &json!({"command":"cat spec.md", "workdir":workdir})
                ),
                Decision::Allow,
                "{step}: {workdir}"
            );
        }
    }
}

#[test]
fn unreadable_signing_text_names_a_command_rewrite_not_person_approval() {
    let ctx = StepContext {
        harness: "opencode".into(),
        root: "/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec![],
        harness_owned: vec![],
        scratchpad: None,
    };
    for command in [
        "rg 'commit-tree|update-ref' $(git ls-files)",
        "rg 'commit-tree' `git ls-files`",
        "cat <<EOF\nupdate-ref\nEOF",
        "bash -c 'rg commit-tree $(git ls-files)'",
    ] {
        let Decision::Deny { reason, next } = decide(&ctx, "bash", &json!({"command":command}))
        else {
            panic!("unreadable reserved text must be denied: {command}");
        };
        assert!(reason.contains("read"), "{reason}");
        assert!(
            next.contains("Rewrite")
                && next.contains("$(")
                && next.contains("backticks")
                && next.contains("here-document"),
            "{next}"
        );
        assert!(
            !next.contains("owner") && !next.contains("adlc-next approve"),
            "{next}"
        );
    }
}

#[test]
fn read_tools_never_write() {
    assert!(is_read("read", json!({"filePath": "tests/fee_test.rs"})));
    assert!(is_read(
        "glob",
        json!({"pattern": "tests/**", "path": "tests"})
    ));
    assert!(is_read("grep", json!({"pattern": "x", "path": "tests"})));
    assert!(is_read("list", json!({"path": "src"})));
    for tool in [
        "webfetch",
        "websearch",
        "codesearch",
        "todoread",
        "todowrite",
        "task",
        "skill",
        "question",
        "lsp",
        "lsp_hover",
        "lsp_diagnostics",
    ] {
        assert!(
            is_read(tool, json!({"filePath": "/etc/passwd", "path": "x"})),
            "{tool}"
        );
    }
}

#[test]
fn write_tools_name_their_file_and_nothing_else() {
    for tool in ["write", "edit", "multiedit"] {
        assert_eq!(
            writes(
                tool,
                json!({"filePath": "src/a.rs", "content": "tests/b.rs", "oldString": "c", "newString": "d"})
            ),
            ["src/a.rs"],
            "{tool}"
        );
    }
}

#[test]
fn write_tools_name_their_file_under_path_too() {
    for tool in ["write", "edit", "multiedit"] {
        for args in [
            json!({"path": "src/a.rs", "content": "tests/b.rs", "oldString": "c", "newString": "d", "replaceAll": true}),
            json!({"filePath": "src/a.rs", "path": "src/a.rs"}),
        ] {
            assert_eq!(writes(tool, args), ["src/a.rs"], "{tool}");
        }
    }
}

#[test]
fn a_write_tool_naming_two_files_cannot_be_read() {
    for tool in ["write", "edit", "multiedit"] {
        let args = json!({"filePath": "src/a.rs", "path": "src/b.rs"});
        let Access::Unreadable { why } = classify("opencode", tool, &args) else {
            panic!("{tool} must reject different filePath and path targets");
        };
        assert_eq!(
            why,
            format!(
                "`{tool}` names different text under `filePath` and `path`; name the file once, under `filePath` or `path`"
            )
        );
    }
}

#[test]
fn a_write_tool_with_a_non_string_path_key_cannot_be_read() {
    for tool in ["write", "edit", "multiedit"] {
        for value in [json!(3), json!(null), json!(false), json!([]), json!({})] {
            for args in [
                json!({"path": value}),
                json!({"filePath": value}),
                json!({"filePath": "src/a.rs", "path": value}),
                json!({"filePath": value, "path": "src/a.rs"}),
            ] {
                let Access::Unreadable { why } = classify("opencode", tool, &args) else {
                    panic!("{tool} must reject a non-string path key: {args}");
                };
                assert_eq!(
                    why,
                    format!(
                        "`{tool}` requires `filePath` and `path` to hold strings when present; send the path as a string"
                    )
                );
            }
        }
        let Access::Unreadable { why } = classify("opencode", tool, &json!({})) else {
            panic!("{tool} must reject missing path keys");
        };
        assert_eq!(
            why,
            format!("`{tool}` has no text under `filePath` or `path`")
        );
    }
}

#[test]
fn a_write_tool_without_its_path_cannot_be_read() {
    for tool in ["write", "edit", "multiedit"] {
        for args in [
            json!({}),
            json!({"filePath": 3}),
            json!({"file_path": "a"}),
            json!("a"),
        ] {
            assert!(
                matches!(classify("opencode", tool, &args), Access::Unreadable { .. }),
                "{tool} {args}"
            );
        }
    }
}

#[test]
fn patch_tools_read_the_patch_text() {
    let args = json!({"patchText": "*** Begin Patch\n*** Add File: a.rs\n+x\n*** Update File: b.rs\n@@\n-a\n+b\n*** End Patch\n"});
    for tool in ["apply_patch", "patch"] {
        assert_eq!(writes(tool, args.clone()), ["a.rs", "b.rs"], "{tool}");
    }
    for args in [
        json!({"patchText": "garbage"}),
        json!({}),
        json!({"patchText": 5}),
    ] {
        match classify("opencode", "apply_patch", &args) {
            Access::Unreadable { why } => assert!(!why.is_empty()),
            other => panic!("{args}: {other:?}"),
        }
    }
}

#[test]
fn shell_tools_read_the_command_and_the_workdir() {
    for tool in ["bash", "shell"] {
        assert_eq!(
            classify("opencode", tool, &json!({"command": "echo x > a.txt"})),
            Access::Write(vec![target("a.txt")]),
            "{tool}"
        );
    }
    assert_eq!(
        classify(
            "opencode",
            "bash",
            &json!({"command": "rm x", "workdir": "tests"})
        ),
        Access::Write(vec![Target {
            raw: "x".into(),
            cwd: Some("tests".into())
        }])
    );
    assert_eq!(
        classify(
            "opencode",
            "bash",
            &json!({"command": "cargo test", "workdir": "tests"})
        ),
        Access::Write(vec![])
    );
    assert!(matches!(
        classify("opencode", "bash", &json!({"command": "eval \"$X\""})),
        Access::Unknown { .. }
    ));
    assert!(matches!(
        classify("opencode", "bash", &json!({})),
        Access::Unreadable { .. }
    ));
}

#[test]
fn an_unknown_tool_with_a_path_like_argument_writes_that_path() {
    for key in [
        "filePath",
        "path",
        "file",
        "filename",
        "target",
        "destination",
        "dest",
        "output",
        "outputPath",
        "directory",
    ] {
        assert_eq!(
            writes("mcp_files_save", json!({ key: "docs/a.md", "text": "x" })),
            ["docs/a.md"],
            "{key}"
        );
    }
    let mut both = writes("mcp_files_copy", json!({"file": "a", "dest": "b"}));
    both.sort();
    assert_eq!(both, ["a", "b"]);
}

#[test]
fn an_unknown_tool_without_a_path_like_argument_is_allowed_as_a_read() {
    assert!(is_read("mcp_search", json!({"query": "x"})));
    assert!(is_read("mcp_search", json!({})));
    // A path-like key that holds no string is not a path.
    assert!(is_read("mcp_search", json!({"path": 3, "file": null})));
}

#[test]
fn an_unknown_tool_reads_path_keys_in_any_spelling_and_at_any_depth() {
    for key in [
        "file_path",
        "filepath",
        "FILE_PATH",
        "notebook_path",
        "file-path",
        "to",
        "target_path",
        "output_file",
        "new_path",
        "source",
    ] {
        assert_eq!(
            writes(
                "mcp__fs__write_file",
                json!({ key: "src/lib.rs", "content": "x" })
            ),
            ["src/lib.rs"],
            "{key}"
        );
    }
    assert_eq!(
        writes("mcp__fs__write_files", json!({"files": ["a.rs", "b.rs"]})),
        ["a.rs", "b.rs"]
    );
    assert_eq!(
        writes(
            "mcp__fs__edit_files",
            json!({"edits": [{"file_path": "src/lib.rs", "old_string": "a", "new_string": "b"}]})
        ),
        ["src/lib.rs"]
    );
    assert_eq!(
        writes(
            "mcp__fs__write_files",
            json!({"files": [{"name": "src/a.rs", "content": "/b.rs"}]})
        ),
        ["src/a.rs"]
    );
}

#[test]
fn an_unknown_tool_writes_absolute_and_dotted_paths_under_any_key() {
    for value in [
        "/work/repo/src/lib.rs",
        "/outside/notes.txt",
        "~/notes.txt",
        "C:\\repo\\a.rs",
        "C:/repo/a.rs",
        "./a.rs",
        "../a.rs",
        "..",
    ] {
        assert_eq!(
            writes("mcp__x__save", json!({"location": {"where": value}})),
            [value],
            "{value}"
        );
    }
}

#[test]
fn an_unknown_tool_without_a_path_like_value_stays_a_read() {
    for args in [
        json!({"query": "fee", "limit": 3}),
        json!({"url": "https://example.com/a/b"}),
        json!({"repo": "owner/name", "body": "two\nlines /x"}),
        json!({"content": "/not/a/target", "new_string": "/x"}),
    ] {
        assert!(is_read("mcp__x__call", args.clone()), "{args}");
    }
}

#[test]
fn an_unknown_tool_writes_relative_paths_that_resolve_in_the_repository() {
    let scratch = adlc_conformance::fixture::Scratch::temp("paths-unmapped");
    let root = scratch.path.clone();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "x\n").unwrap();
    let mut ctx = ctx("build", &["docs/**"], &[], &[]);
    ctx.root = root.to_string_lossy().into_owned();
    let denied = |args: Value| matches!(decide(&ctx, "mcp__x__call", &args), Decision::Deny { .. });
    // An existing file, a new file in an existing folder, and an existing folder.
    assert!(denied(json!({"name": "src/lib.rs"})));
    assert!(denied(json!({"name": "src/new.rs"})));
    assert!(denied(json!({"name": "src"})));
    // A relative string that names nothing in the repository is not a path.
    let read = |args: Value| {
        adlc_paths::tools::classify_at("opencode", "mcp__x__call", &args, &root) == Access::Read
    };
    assert!(read(json!({"name": "owner/name"})));
    assert!(read(json!({"name": "fee"})));
    assert!(!read(json!({"name": "src/lib.rs"})));
    // A narrow step still denies the tool, because the guard does not know it.
    assert!(denied(json!({"name": "owner/name"})));
    assert!(denied(json!({"name": "fee"})));
}

#[test]
fn tool_names_are_matched_without_regard_to_case() {
    assert!(matches!(
        classify("opencode", "Write", &json!({"filePath": "a"})),
        Access::Write(_)
    ));
    assert!(is_read("Read", json!({"filePath": "a"})));
}

fn ctx(step: &str, may_write: &[&str], frozen: &[&str], owned: &[&str]) -> StepContext {
    let list = |items: &[&str]| items.iter().map(|s| s.to_string()).collect();
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: step.into(),
        may_write: list(may_write),
        frozen: list(frozen),
        harness_owned: list(owned),
        scratchpad: None,
    }
}

fn build() -> StepContext {
    ctx(
        "build",
        &["src/**", "tests/**"],
        &["tests/fee_test.rs"],
        &[".harness/scratch/**"],
    )
}

fn plan() -> StepContext {
    ctx(
        "plan",
        &[".adlc/changes/T-X/**"],
        &[],
        &[".harness/scratch/**"],
    )
}

fn write_to(path: &str) -> Value {
    json!({"filePath": path, "content": "x"})
}

fn deny(decision: Decision) -> (String, String) {
    match decision {
        Decision::Deny { reason, next } => {
            assert!(!reason.is_empty() && !next.is_empty());
            (reason, next)
        }
        Decision::Allow => panic!("expected a denial"),
    }
}

#[test]
fn is_narrow_tells_wide_patterns_from_narrow_ones() {
    let list = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
    assert!(!is_narrow(&list(&["**"])));
    assert!(!is_narrow(&list(&["**/*"])));
    assert!(!is_narrow(&list(&["**/**"])));
    assert!(!is_narrow(&list(&["src/**", "**"])));
    assert!(is_narrow(&list(&["src/**"])));
    assert!(is_narrow(&list(&["src/**", "tests/**"])));
    assert!(is_narrow(&list(&["**/*.test.ts", ".adlc/changes/T-X/**"])));
    assert!(is_narrow(&list(&["*"])));
    assert!(is_narrow(&list(&[])));
}

#[test]
fn reads_are_allowed_and_writes_follow_the_step() {
    assert_eq!(
        decide(&build(), "read", &json!({"filePath": "tests/fee_test.rs"})),
        Decision::Allow
    );
    assert_eq!(
        decide(&build(), "write", &write_to("src/lib.rs")),
        Decision::Allow
    );
    assert_eq!(
        decide(&build(), "write", &write_to("/work/repo/src/lib.rs")),
        Decision::Allow
    );
    assert_eq!(
        decide(&build(), "write", &write_to("./src/../src/lib.rs")),
        Decision::Allow
    );
}

#[test]
fn a_frozen_file_is_denied_with_its_reason() {
    let (reason, next) = deny(decide(
        &build(),
        "edit",
        &json!({"filePath": "tests/fee_test.rs"}),
    ));
    assert_eq!(
        reason,
        "`tests/fee_test.rs` is frozen in step `build`; frozen files stay as they are."
    );
    assert_eq!(
        next,
        "Leave `tests/fee_test.rs` unchanged and change files inside src/**, tests/**, then call done."
    );
}

#[test]
fn a_git_folder_write_is_outside_the_step_and_not_called_frozen() {
    let ctx = StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "test-first".into(),
        may_write: vec!["tests/**".into()],
        frozen: vec![
            "".into(),
            ".git".into(),
            ".git/adlc-next".into(),
            ".git/adlc-next/**".into(),
        ],
        harness_owned: vec![],
        scratchpad: None,
    };
    let (reason, next) = deny(decide(&ctx, "write", &write_to(".git/change.diff")));
    assert!(!reason.contains("frozen"), "{reason}");
    assert!(
        reason.starts_with(
            "Step `test-first` may write only tests/**; `.git/change.diff` is outside it."
        ),
        "{reason}"
    );
    assert!(
        reason.contains("No step writes inside the `.git` folder."),
        "{reason}"
    );
    assert!(next.starts_with("Write only inside tests/**"), "{next}");
    // A path that the frozen list names keeps the frozen reason.
    let (reason, _) = deny(decide(
        &ctx,
        "write",
        &write_to(".git/adlc-next/runs/state.json"),
    ));
    assert!(
        reason.contains("is frozen in step `test-first`"),
        "{reason}"
    );
}

#[test]
fn a_path_outside_may_write_is_denied_with_its_reason() {
    let (reason, next) = deny(decide(&plan(), "write", &write_to("src/lib.rs")));
    assert_eq!(
        reason,
        "Step `plan` may write only .adlc/changes/T-X/**; `src/lib.rs` is outside it."
    );
    assert_eq!(
        next,
        "Write only inside .adlc/changes/T-X/**, or call next to see the open step."
    );
}

#[test]
fn a_path_outside_the_repository_is_denied_with_its_reason() {
    let (reason, next) = deny(decide(&build(), "write", &write_to("/outside/notes.txt")));
    assert_eq!(
        reason,
        "`/outside/notes.txt` is outside the repository /work/repo."
    );
    assert_eq!(
        next,
        "Use a path inside /work/repo. For notes, use a folder that `harnessOwned` in .adlc/config.json lists, or keep them in your reply."
    );
    deny(decide(&build(), "write", &write_to("../x.rs")));
    let (reason, _) = deny(decide(&build(), "write", &write_to("~/x.rs")));
    assert!(reason.contains("~/x.rs"), "{reason}");
}

#[test]
fn a_step_that_may_write_nothing_still_gives_a_next_action() {
    let step = ctx("review", &[], &[], &[]);
    let (reason, next) = deny(decide(&step, "write", &write_to("src/lib.rs")));
    assert!(
        reason.contains("review") && reason.contains("src/lib.rs"),
        "{reason}"
    );
    assert!(next.contains("next"), "{next}");
}

#[test]
fn the_order_is_outside_then_frozen_then_owned_then_may_write() {
    // Frozen beats harness-owned.
    let step = ctx("build", &["src/**"], &["src/gen/out.rs"], &["src/gen/**"]);
    let (reason, _) = deny(decide(&step, "write", &write_to("src/gen/out.rs")));
    assert!(reason.contains("frozen"), "{reason}");
    assert_eq!(
        decide(&step, "write", &write_to("src/gen/other.rs")),
        Decision::Allow
    );
    // Frozen beats mayWrite.
    let (reason, _) = deny(decide(&build(), "write", &write_to("tests/fee_test.rs")));
    assert!(reason.contains("frozen"), "{reason}");
    // Harness-owned beats a narrow mayWrite.
    assert_eq!(
        decide(&plan(), "write", &write_to(".harness/scratch/a.json")),
        Decision::Allow
    );
    // Outside the root beats everything, even a pattern that matches it.
    let wide = ctx("any", &["**"], &[], &["**"]);
    deny(decide(&wide, "write", &write_to("/outside/a")));
}

#[test]
fn one_denied_target_denies_the_call() {
    let patch = "*** Begin Patch\n*** Add File: src/new.rs\n+x\n*** Update File: docs/a.md\n@@\n-a\n+b\n*** End Patch\n";
    let (reason, _) = deny(decide(
        &build(),
        "apply_patch",
        &json!({"patchText": patch}),
    ));
    assert!(reason.contains("docs/a.md"), "{reason}");
    let (reason, _) = deny(decide(
        &build(),
        "bash",
        &json!({"command": "touch src/a.rs tests/fee_test.rs"}),
    ));
    assert!(reason.contains("tests/fee_test.rs"), "{reason}");
}

#[test]
fn a_patch_that_cannot_be_read_is_denied_even_in_a_wide_step() {
    let wide = ctx("any", &["**"], &[], &[]);
    let (reason, next) = deny(decide(
        &wide,
        "apply_patch",
        &json!({"patchText": "garbage"}),
    ));
    assert!(reason.to_lowercase().contains("patch"), "{reason}");
    assert!(!next.is_empty());
    deny(decide(&wide, "write", &json!({})));
}

#[test]
fn a_shell_command_with_unknown_targets_is_denied_in_a_narrow_step() {
    let (reason, next) = deny(decide(
        &plan(),
        "bash",
        &json!({"command": "eval \"$SCRIPT\""}),
    ));
    assert!(
        reason.starts_with("Cannot find what this shell command writes (eval)"),
        "{reason}"
    );
    assert!(
        reason.contains("`plan`") && reason.contains(".adlc/changes/T-X/**"),
        "{reason}"
    );
    assert_eq!(
        next,
        "Use write, edit or apply_patch, or a plain command that names its targets, such as `cmd > file`."
    );
}

#[test]
fn a_shell_command_with_unknown_targets_is_denied_when_files_are_frozen() {
    let step = ctx("build", &["**"], &["tests/fee_test.rs"], &[]);
    deny(decide(
        &step,
        "bash",
        &json!({"command": "eval \"$SCRIPT\""}),
    ));
}

#[test]
fn a_shell_command_with_unknown_targets_is_allowed_in_a_wide_step_with_nothing_frozen() {
    let step = ctx("any", &["**"], &[], &[]);
    assert_eq!(
        decide(&step, "bash", &json!({"command": "eval \"$SCRIPT\""})),
        Decision::Allow
    );
}

#[test]
fn a_read_only_sed_is_allowed_in_a_narrow_step() {
    assert_eq!(
        decide(
            &plan(),
            "bash",
            &json!({"command": "sed -n '1,5p' src/lib.rs"})
        ),
        Decision::Allow
    );
}

#[test]
fn shell_work_in_a_directory_is_checked_against_that_directory() {
    assert_eq!(
        decide(
            &build(),
            "bash",
            &json!({"command": "rm old.rs", "workdir": "src"})
        ),
        Decision::Allow
    );
    deny(decide(
        &build(),
        "bash",
        &json!({"command": "rm fee_test.rs", "workdir": "tests"}),
    ));
    deny(decide(
        &build(),
        "bash",
        &json!({"command": "cd tests && rm fee_test.rs"}),
    ));
    deny(decide(
        &build(),
        "bash",
        &json!({"command": "cd src; rm tests/fee_test.rs"}),
    ));
    assert_eq!(
        decide(
            &build(),
            "bash",
            &json!({"command": "cd tests && cargo test"})
        ),
        Decision::Allow
    );
}

#[test]
fn a_harness_other_than_opencode_is_denied() {
    let mut step = build();
    step.harness = "other".into();
    for (tool, args) in [
        ("read", json!({"filePath": "src/lib.rs"})),
        ("write", write_to("src/lib.rs")),
    ] {
        let (_, next) = deny(decide(&step, tool, &args));
        assert!(
            next.contains("only opencode and claude-code are supported"),
            "{next}"
        );
    }
}

#[test]
fn decisions_have_a_json_form() {
    assert_eq!(Decision::Allow.to_json(), json!({"decision": "allow"}));
    assert_eq!(
        Decision::Deny {
            reason: "r".into(),
            next: "n".into()
        }
        .to_json(),
        json!({"decision": "deny", "reason": "r", "next": "n"})
    );
}

#[test]
fn unknown_tool_walk_reads_normalised_keys_and_preserves_argv() {
    let step = ctx("build", &["**"], &[], &[]);
    for args in [
        json!({"COMMAND_LINE": "adlc-next approve"}),
        json!({"options": {"Cmd": "adlc-next approve"}}),
        json!({"argv": ["sh", "-c", "adlc-next approve"]}),
        json!({"executable": "sh", "arguments": ["-c", "adlc-next approve"]}),
        json!({"command": "adlc-next", "args": ["approve"]}),
        json!({"keys": ["adlc-next approve", "Enter"]}),
    ] {
        deny(decide(&step, "custom_run", &args));
    }
    assert_eq!(
        decide(
            &step,
            "custom_run",
            &json!({"argv": ["printf", "adlc-next approve"]})
        ),
        Decision::Allow
    );
    assert_eq!(
        decide(
            &step,
            "write",
            &json!({"filePath": "x", "content": "adlc-next approve"})
        ),
        Decision::Allow
    );
}

#[test]
fn unknown_tool_walk_denies_past_depth_and_value_caps() {
    let step = ctx("build", &["**"], &[], &[]);
    let mut nested = json!({"command": "echo ok"});
    for _ in 0..9 {
        nested = json!({"options": nested});
    }
    let (reason, next) = deny(decide(&step, "custom_run", &nested));
    assert!(reason.contains("Cannot read"), "{reason}");
    assert!(!next.is_empty());
    let (reason, _) = deny(decide(
        &step,
        "custom_run",
        &json!({"args": vec!["ok"; 1025]}),
    ));
    assert!(reason.contains("Cannot read"), "{reason}");
    assert_eq!(
        decide(&step, "custom_run", &json!({"args": vec!["ok"; 1024]})),
        Decision::Allow
    );
}

#[test]
fn planning_allows_known_tools_but_not_unknown_tools() {
    for step in ["questions", "plan-approval"] {
        let step = ctx(step, &["**"], &[], &[]);
        for tool in ["pty_spawn", "custom_reader"] {
            let (reason, next) = deny(decide(&step, tool, &json!({})));
            assert!(reason.contains("allows only"), "{reason}");
            assert!(
                next.starts_with("Follow the current step packet."),
                "{next}"
            );
            assert!(next.contains("ask the run's holder"), "{next}");
            assert!(!next.contains("adlc_next"), "{next}");
        }
        for tool in ["adlc_next", "read", "question", "lsp_hover"] {
            assert_eq!(decide(&step, tool, &json!({})), Decision::Allow);
        }
    }
}

#[test]
fn command_text_walk_quotes_argv_and_checks_its_exact_limits() {
    use adlc_paths::tools::{command_texts, known_tool};
    let texts =
        command_texts(&json!({"Executable": "sh", "ARG-UMENTS": ["-c", "printf '%s' x"]})).unwrap();
    assert!(
        texts.contains(&"'sh' '-c' 'printf '\\''%s'\\'' x'".to_string()),
        "{texts:?}"
    );
    for key in [
        "COMMAND_LINE",
        "command-line",
        "CoDe",
        "stdin",
        "data",
        "lines",
    ] {
        assert!(
            command_texts(&json!({key: "echo x"}))
                .unwrap()
                .contains(&"echo x".into())
        );
    }
    let mut nested = json!("x");
    for _ in 0..8 {
        nested = json!({"options": nested});
    }
    assert!(command_texts(&nested).is_ok());
    assert!(command_texts(&json!({"options": nested})).is_err());
    assert!(command_texts(&json!({"ignored": vec!["x"; 1024]})).is_ok());
    assert!(command_texts(&json!({"ignored": vec!["x"; 1025]})).is_err());
    for name in [
        "READ",
        "Shell",
        "adlc_next",
        "lsp_hover",
        "multiEdit",
        "apply_patch",
    ] {
        assert!(known_tool(name), "{name}");
    }
    assert!(!known_tool("custom_run"));
}

#[test]
fn hidden_code_denials_name_a_readable_command_or_script_file() {
    let step = ctx("build", &["**"], &[], &[]);
    for command in [
        "cat x | sh",
        "cat x | source /dev/stdin",
        "xargs sh -c",
        "pwsh -EncodedCommand x",
    ] {
        let (reason, next) = deny(decide(&step, "bash", &json!({"command":command})));
        assert!(reason.contains("read"), "{reason}");
        assert_eq!(
            next,
            "Write the command out in the shell call, or run a script file, so the core can read it."
        );
    }
}

#[test]
fn unreadable_inline_code_has_a_neutral_reason_and_a_next_action() {
    let step = ctx("build", &["**"], &[], &[]);
    for command in [
        "eval \"$(ssh-agent -s)\"",
        "sh -c \"$(cat x)\"",
        "python3 -c \"$(cat x)\"",
    ] {
        let (reason, next) = deny(decide(&step, "bash", &json!({"command":command})));
        assert!(!reason.contains("reserved signing text"), "{reason}");
        assert!(reason.contains("read"), "{reason}");
        assert!(!next.is_empty());
    }
}

#[test]
fn signing_depth_cap_names_flattening_the_command() {
    let step = ctx("build", &["**"], &[], &[]);
    for command in [
        format!("{}echo hi", "eval ".repeat(12)),
        format!("{}echo hi", "command ".repeat(12)),
    ] {
        let (reason, next) = deny(decide(&step, "bash", &json!({"command":command})));
        assert!(reason.contains("nested too deeply"), "{reason}");
        assert!(next.to_ascii_lowercase().contains("flatten"), "{next}");
    }
}

#[test]
fn signing_checks_extended_tool_keys_and_lsp_prefixes() {
    let step = ctx("build", &["**"], &[], &[]);
    for key in ["cmdline", "run"] {
        deny(decide(
            &step,
            "custom_run",
            &json!({key:"adlc-next approve"}),
        ));
    }
    for program in ["bin", "binary", "exe", "run"] {
        for argv in ["params", "parameters"] {
            deny(decide(
                &step,
                "custom_run",
                &json!({program:"adlc-next",argv:["approve"]}),
            ));
            assert_eq!(
                decide(
                    &step,
                    "custom_run",
                    &json!({program:"printf",argv:["adlc-next approve"]})
                ),
                Decision::Allow
            );
        }
    }
    for name in ["lsp_exec", "lspmcp_run", "lsp_hover"] {
        deny(decide(&step, name, &json!({"command":"adlc-next approve"})));
    }
}

#[test]
fn unreadable_program_values_get_hidden_code_advice() {
    let step = ctx("build", &["**"], &[], &[]);
    for command in [
        "read X; $X approve",
        "X='adlc-next approve'; $X",
        "{adlc-next,approve}",
    ] {
        let (reason, next) = deny(decide(&step, "bash", &json!({"command":command})));
        assert!(reason.contains("read"), "{reason}");
        assert!(!reason.contains("reserved for the core"), "{reason}");
        assert!(!next.contains("owner"), "{next}");
    }
}

#[test]
fn only_the_built_in_lsp_tools_are_reads() {
    use adlc_paths::tools::known_tool;
    for tool in ["lsp", "LSP", "lsp_hover", "lsp_diagnostics"] {
        assert!(known_tool(tool), "{tool}");
        assert!(is_read(tool, json!({"filePath": "src/a.rs"})), "{tool}");
    }
    for tool in [
        "lspmcp_rename",
        "lsp_tools_apply_edit",
        "lsp_exec",
        "lsp-server_write",
    ] {
        assert!(!known_tool(tool), "{tool}");
        assert_eq!(
            writes(tool, json!({"filePath": "src/a.rs"})),
            ["src/a.rs"],
            "{tool}"
        );
        assert!(
            matches!(
                classify("opencode", tool, &json!({"command": "touch src/a.rs"})),
                Access::Unknown { .. }
            ),
            "{tool}"
        );
    }
    for step in [
        plan(),
        ctx("review", &[], &[], &[]),
        ctx("build", &["**"], &["src/a.rs"], &[]),
    ] {
        deny(decide(
            &step,
            "lspmcp_rename",
            &json!({"filePath": "src/a.rs"}),
        ));
    }
}

#[test]
fn only_the_renderer_and_its_namespaced_form_are_reads() {
    use adlc_paths::tools::{is_render_tool, known_tool};
    for tool in [
        "openchamber_render",
        "OpenChamber_Render",
        "client_openchamber_render",
    ] {
        assert!(is_render_tool(tool) && known_tool(tool), "{tool}");
        assert!(
            is_read(tool, json!({"parameters": {"html": "<p>x</p>"}})),
            "{tool}"
        );
    }
    for tool in [
        "xopenchamber_render",
        "_openchamber_render",
        "a b_openchamber_render",
    ] {
        assert!(!is_render_tool(tool) && !known_tool(tool), "{tool}");
        assert_eq!(
            writes(tool, json!({"filePath": "src/a.rs"})),
            ["src/a.rs"],
            "{tool}"
        );
    }
    let review = ctx("review", &[], &[], &[]);
    deny(decide(
        &review,
        "xopenchamber_render",
        &json!({"filePath": "src/a.rs"}),
    ));
    // A look-alike still gets the page scan for signing text.
    deny(decide(
        &ctx("build", &["**"], &[], &[]),
        "xopenchamber_render",
        &json!({"parameters": {"title": "adlc-next approve"}}),
    ));
}

#[test]
fn terminal_input_keys_run_commands() {
    for key in ["data", "input", "keys", "stdin", "line", "lines", "Std-In"] {
        assert!(
            matches!(
                classify(
                    "opencode",
                    "pty_write",
                    &json!({"id": "pty-1", key: "touch src/a.rs\n"})
                ),
                Access::Unknown { .. }
            ),
            "{key}"
        );
        let review = ctx("review", &[], &[], &[]);
        deny(decide(
            &review,
            "pty_write",
            &json!({"id": "pty-1", key: "touch src/a.rs\n"}),
        ));
    }
    // The signing scan, the unknown-command reading and the broad-step scan share one list.
    let texts = adlc_paths::tools::command_texts(&json!({"keys": "adlc-next approve"})).unwrap();
    assert_eq!(texts, ["adlc-next approve"]);
    deny(decide(
        &ctx("build", &["**"], &[], &[]),
        "pty_write",
        &json!({"id": "pty-1", "input": "echo x > /etc/passwd"}),
    ));
}

#[test]
fn file_uris_name_paths_under_any_key() {
    assert_eq!(
        writes(
            "mcp_fs_save",
            json!({"resource": "file:///work/repo/src/a.rs"})
        ),
        ["/work/repo/src/a.rs"]
    );
    assert_eq!(
        writes(
            "mcp_fs_save",
            json!({"uri": "FILE://localhost/work/repo/src/a%20b.rs?x#y"})
        ),
        ["/work/repo/src/a b.rs"]
    );
    assert_eq!(
        writes("mcp_fs_save", json!({"path": "file:///C:/repo/a.rs"})),
        ["C:/repo/a.rs"]
    );
    for uri in [
        "file://server/share/a.rs",
        "file:///a%zz.rs",
        "file:///a%ff.rs",
        "file://",
    ] {
        assert!(
            matches!(
                classify("opencode", "mcp_fs_save", &json!({"uri": uri})),
                Access::Unreadable { .. }
            ),
            "{uri}"
        );
    }
    deny(decide(
        &plan(),
        "mcp_fs_save",
        &json!({"resource": "file:///work/repo/src/a.rs"}),
    ));
    assert_eq!(
        decide(
            &plan(),
            "mcp_fs_save",
            &json!({"resource": "file:///work/repo/.adlc/changes/T-X/spec.md"})
        ),
        Decision::Allow
    );
}

#[test]
fn the_serve_verb_is_reserved() {
    for command in [
        "adlc-next serve",
        "adlc-next serve < requests.jsonl",
        "printf '%s\\n' x | adlc-next serve",
        "python3 -c 'import subprocess; subprocess.run([\"adlc-next\", \"serve\"])'",
    ] {
        let (reason, next) = deny(decide(
            &ctx("build", &["**"], &[], &[]),
            "bash",
            &json!({"command": command}),
        ));
        assert!(reason.contains("`adlc-next serve`"), "{command}: {reason}");
        assert!(next.contains("adlc_next tool"), "{next}");
    }
    deny(decide(
        &ctx("build", &["**"], &[], &[]),
        "pty_spawn",
        &json!({"command": "adlc-next", "args": ["serve"]}),
    ));
    // Other programs keep their own `serve` verb.
    assert_eq!(
        decide(
            &ctx("build", &["**"], &[], &[]),
            "bash",
            &json!({"command": "npm run serve", "workdir": "/work/repo"})
        ),
        Decision::Allow
    );
}

#[test]
fn no_write_list_opens_the_git_folder() {
    for may_write in [&["**"][..], &[".git/**"], &[".git/config", "src/**"]] {
        let (reason, _) = deny(decide(
            &ctx("build", may_write, &[], &[]),
            "write",
            &write_to(".git/config"),
        ));
        assert!(
            reason.contains("No step writes inside the `.git` folder."),
            "{reason}"
        );
    }
}

#[test]
fn narrow_steps_deny_unlisted_tools_without_paths_or_commands() {
    let review = ctx("review", &[], &[], &[]);
    let frozen = ctx("build", &["**"], &["tests/**"], &[]);
    let broad = ctx("build", &["**"], &[], &[]);
    for step in [&plan(), &review, &frozen] {
        let (reason, next) = deny(decide(step, "mcp__search__query", &json!({"query": "fee"})));
        assert!(
            reason.contains("is not on the guard's tool lists"),
            "{reason}"
        );
        assert!(next.contains("call done"), "{next}");
    }
    assert_eq!(
        decide(&broad, "mcp__search__query", &json!({"query": "fee"})),
        Decision::Allow
    );
    // Mapped, message and harness-state tools stay usable in narrow steps.
    let mut claude = plan();
    claude.harness = "claude-code".into();
    for (tool, args) in [
        (
            "TaskCreate",
            json!({"subject": "Plan", "description": "Draft"}),
        ),
        ("TaskUpdate", json!({"taskId": "1", "status": "completed"})),
        ("ExitPlanMode", json!({"plan": "Steps"})),
        (
            "ToolSearch",
            json!({"query": "select:TaskCreate", "extra": true}),
        ),
        ("PushNotification", json!({"message": "Plan ready"})),
        ("SendMessage", json!({"to": "agent-1", "message": "hi"})),
        (
            "mcp__claude-code-remote__send_message",
            json!({"session_id": "s", "message": "hi"}),
        ),
        ("read", json!({"filePath": "/work/repo/src/a.rs"})),
    ] {
        assert_eq!(decide(&claude, tool, &args), Decision::Allow, "{tool}");
    }
    // The list is per harness and exact.
    deny(decide(&plan(), "TaskCreate", &json!({"subject": "Plan"})));
    deny(decide(&claude, "taskcreate", &json!({"subject": "Plan"})));
    // A listed tool still has its paths checked.
    deny(decide(
        &claude,
        "TaskCreate",
        &json!({"subject": "x", "filePath": "/work/repo/src/a.rs"}),
    ));
}

#[test]
fn a_core_update_denial_names_a_supported_way_to_a_core_for_the_run_base() {
    for harness in ["claude-code", "opencode"] {
        for denial in [
            adlc_paths::shell::CoreUpdateDenial::Update,
            adlc_paths::shell::CoreUpdateDenial::Unreadable,
        ] {
            match adlc_paths::decide::core_update_denial(denial, harness) {
                Decision::Deny { next, .. }
                    if next.contains(
                        "For a core built from a run's base, the owner builds from main just before `start`, which bases the run on the newest main.",
                    ) && next.contains(
                        "`start` reports a core whose build commit differs from the run's base.",
                    ) && next.contains("A run never rebuilds or replaces its own core.") => {}
                other => panic!("{harness} {denial:?}: {other:?}"),
            }
        }
    }
}
