//! Which tool arguments are paths, and the decisions that follow from them.

use crate::table::{DENY, Want, expect, next, reason, report};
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

fn bash(command: &str) -> Value {
    json!({ "command": command })
}

const UPDATE_RESERVED: Want = Want::Deny {
    reason: &["Updating adlc-next is reserved for the owner."],
    next: &["kind `update-core`", "`adlc-next update` in their terminal"],
};

#[test]
fn tool_calls_get_the_right_decision() {
    let wide = ctx("any", &["**"], &[], &[]);
    let broad = ctx("build", &["**"], &[], &[]);
    let review = ctx("review", &[], &[], &[]);
    let mut other_harness = build();
    other_harness.harness = "other".into();
    // The reserved-verb cases ran in a root at `/repo`.
    let mut at_repo = broad.clone();
    at_repo.root = "/repo".into();
    let mut rows: Vec<(String, StepContext, &str, Value, Want)> = Vec::new();
    let mut add = |name: &str, step: &StepContext, tool: &'static str, args: Value, want: Want| {
        rows.push((name.to_string(), step.clone(), tool, args, want));
    };

    // The step rules.
    let built = build();
    add(
        "a read of a frozen file",
        &built,
        "read",
        json!({"filePath": "tests/fee_test.rs"}),
        Want::Allow,
    );
    for path in ["src/lib.rs", "/work/repo/src/lib.rs", "./src/../src/lib.rs"] {
        add(
            "a write inside the step",
            &built,
            "write",
            write_to(path),
            Want::Allow,
        );
    }
    add(
        "a frozen file is denied with its reason",
        &built,
        "edit",
        json!({"filePath": "tests/fee_test.rs"}),
        Want::Deny {
            reason: &[
                "`tests/fee_test.rs` is frozen in step `build`; frozen files stay as they are.",
            ],
            next: &[
                "Leave `tests/fee_test.rs` unchanged and change files inside src/**, tests/**, then call done.",
            ],
        },
    );
    add(
        "a path outside mayWrite is denied with its reason",
        &plan(),
        "write",
        write_to("src/lib.rs"),
        Want::Deny {
            reason: &[
                "Step `plan` may write only .adlc/changes/T-X/**; `src/lib.rs` is outside it.",
            ],
            next: &["Write only inside .adlc/changes/T-X/**, or call next to see the open step."],
        },
    );
    add(
        "a path outside the repository is denied with its reason",
        &built,
        "write",
        write_to("/outside/notes.txt"),
        Want::Deny {
            reason: &["`/outside/notes.txt` is outside the repository /work/repo."],
            next: &[
                "Use a path inside /work/repo. For notes, use a folder that `harnessOwned` in .adlc/config.json lists, or keep them in your reply.",
            ],
        },
    );
    add(
        "a parent path is outside the repository",
        &built,
        "write",
        write_to("../x.rs"),
        DENY,
    );
    add(
        "a home path is outside the repository",
        &built,
        "write",
        write_to("~/x.rs"),
        reason(&["~/x.rs"]),
    );
    add(
        "a step that may write nothing still gives a next action",
        &review,
        "write",
        write_to("src/lib.rs"),
        Want::Deny {
            reason: &["review", "src/lib.rs"],
            next: &["next"],
        },
    );
    let owned = ctx("build", &["src/**"], &["src/gen/out.rs"], &["src/gen/**"]);
    add(
        "frozen beats harness-owned",
        &owned,
        "write",
        write_to("src/gen/out.rs"),
        reason(&["frozen"]),
    );
    add(
        "harness-owned allows the rest",
        &owned,
        "write",
        write_to("src/gen/other.rs"),
        Want::Allow,
    );
    add(
        "frozen beats mayWrite",
        &built,
        "write",
        write_to("tests/fee_test.rs"),
        reason(&["frozen"]),
    );
    add(
        "harness-owned beats a narrow mayWrite",
        &plan(),
        "write",
        write_to(".harness/scratch/a.json"),
        Want::Allow,
    );
    add(
        "outside the root beats every pattern",
        &ctx("any", &["**"], &[], &["**"]),
        "write",
        write_to("/outside/a"),
        DENY,
    );
    add(
        "one denied patch target denies the call",
        &built,
        "apply_patch",
        json!({"patchText": "*** Begin Patch\n*** Add File: src/new.rs\n+x\n*** Update File: docs/a.md\n@@\n-a\n+b\n*** End Patch\n"}),
        reason(&["docs/a.md"]),
    );
    add(
        "one denied shell target denies the call",
        &built,
        "bash",
        bash("touch src/a.rs tests/fee_test.rs"),
        reason(&["tests/fee_test.rs"]),
    );
    add(
        "an unreadable patch is denied in a wide step",
        &wide,
        "apply_patch",
        json!({"patchText": "garbage"}),
        reason(&["patch"]),
    );
    add(
        "a write without a path is denied in a wide step",
        &wide,
        "write",
        json!({}),
        DENY,
    );
    add(
        "a shell command with unknown targets is denied in a narrow step",
        &plan(),
        "bash",
        bash("eval \"$SCRIPT\""),
        Want::Deny {
            reason: &[
                "Cannot find what this shell command writes (eval)",
                "`plan`",
                ".adlc/changes/T-X/**",
            ],
            next: &[
                "Use write, edit or apply_patch, or a plain command that names its targets, such as `cmd > file`.",
            ],
        },
    );
    add(
        "a shell command with unknown targets is denied when files are frozen",
        &ctx("build", &["**"], &["tests/fee_test.rs"], &[]),
        "bash",
        bash("eval \"$SCRIPT\""),
        DENY,
    );
    add(
        "a shell command with unknown targets is allowed in a wide step with nothing frozen",
        &wide,
        "bash",
        bash("eval \"$SCRIPT\""),
        Want::Allow,
    );
    add(
        "a read-only sed is allowed in a narrow step",
        &plan(),
        "bash",
        bash("sed -n '1,5p' src/lib.rs"),
        Want::Allow,
    );
    add(
        "shell work in a workdir",
        &built,
        "bash",
        json!({"command": "rm old.rs", "workdir": "src"}),
        Want::Allow,
    );
    add(
        "shell work in a frozen workdir",
        &built,
        "bash",
        json!({"command": "rm fee_test.rs", "workdir": "tests"}),
        DENY,
    );
    add(
        "shell work after cd",
        &built,
        "bash",
        bash("cd tests && rm fee_test.rs"),
        DENY,
    );
    add(
        "shell work after a cd that may fail",
        &built,
        "bash",
        bash("cd src; rm tests/fee_test.rs"),
        DENY,
    );
    add(
        "a test run after cd",
        &built,
        "bash",
        bash("cd tests && cargo test"),
        Want::Allow,
    );
    for (tool, args) in [
        ("read", json!({"filePath": "src/lib.rs"})),
        ("write", write_to("src/lib.rs")),
    ] {
        add(
            "a harness other than opencode is denied",
            &other_harness,
            tool,
            args,
            next(&["only opencode and claude-code are supported"]),
        );
    }
    for may_write in [&["**"][..], &[".git/**"], &[".git/config", "src/**"]] {
        add(
            "no write list opens the git folder",
            &ctx("build", may_write, &[], &[]),
            "write",
            write_to(".git/config"),
            reason(&["No step writes inside the `.git` folder."]),
        );
    }

    // Reserved verbs.
    for command in [
        "adlc-next stop",
        "sh -c 'env -i adlc-next stop'",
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
        add(
            "a plain-text stop names stopping, not approval",
            &at_repo,
            "bash",
            bash(command),
            Want::Deny {
                reason: &["Stopping a run is reserved for the person."],
                next: &[
                    "Ask the owner to use the `confirm` action with kind `stop` to stop the run.",
                ],
            },
        );
    }
    add(
        "an unreadable verb names writing it literally",
        &at_repo,
        "bash",
        bash("x=stop; adlc-next $x"),
        Want::Deny {
            reason: &["Cannot establish that this adlc-next command avoids a reserved action."],
            next: &[
                "Write the verb and reserved arguments literally. For an owner decision, use the `confirm` action with the appropriate kind: `stop`, `setting`, `archive`, `skip-team-review`, `resume-run`, or `refreeze-tests`.",
            ],
        },
    );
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
        add(
            "every agent update of the core is reserved for the owner",
            &at_repo,
            "bash",
            bash(command),
            UPDATE_RESERVED,
        );
    }
    for command in [
        "adlc-next update --help",
        "adlc-next help update",
        "adlc-next answer handover-build update",
        "cargo install ripgrep",
        "npm install -g typescript",
    ] {
        add(
            "a command that only names update is allowed",
            &at_repo,
            "bash",
            bash(command),
            Want::Allow,
        );
    }
    for step in ["plan", "build"] {
        let mut step = ctx(step, &["**"], &[], &[]);
        step.root = "/repo".into();
        for command in [
            "adlc-next __complete answer ''",
            "adlc-next __complete",
            "adlc-next --run T __complete done --step ''",
            "sh -c 'adlc-next __complete answer \"\"'",
            "python3 -c 'import subprocess; subprocess.run([\"adlc-next\",\"__complete\",\"answer\"])'",
        ] {
            add(
                "the hidden completion verb is not an agent verb",
                &step,
                "bash",
                bash(command),
                Want::Deny {
                    reason: &["`adlc-next __complete` is for shell completion, not for the agent."],
                    next: &["Use adlc-next status or next to read the run."],
                },
            );
        }
        step.harness = "claude-code".into();
        for command in [
            "adlc-next mcp",
            "adlc-next --session other mcp",
            "printf '%s\\n' '{\"jsonrpc\":\"2.0\"}' | adlc-next mcp",
            "sh -c 'adlc-next mcp < requests.jsonl'",
            "env adlc-next mcp",
            "python3 -c 'import subprocess; subprocess.run([\"adlc-next\",\"mcp\"])'",
        ] {
            add(
                "the MCP server verb is not an agent verb",
                &step,
                "bash",
                bash(command),
                Want::Deny {
                    reason: &[
                        "`adlc-next mcp` is the MCP server that Claude Code starts, not an agent command.",
                    ],
                    next: &["adlc_next tool"],
                },
            );
        }
    }
    for command in [
        "adlc-next serve",
        "adlc-next serve < requests.jsonl",
        "printf '%s\\n' x | adlc-next serve",
        "python3 -c 'import subprocess; subprocess.run([\"adlc-next\", \"serve\"])'",
    ] {
        add(
            "the serve verb is reserved",
            &broad,
            "bash",
            bash(command),
            Want::Deny {
                reason: &["`adlc-next serve`"],
                next: &["adlc_next tool"],
            },
        );
    }
    add(
        "the serve verb is reserved in a terminal tool",
        &broad,
        "pty_spawn",
        json!({"command": "adlc-next", "args": ["serve"]}),
        DENY,
    );
    add(
        "other programs keep their own serve verb",
        &broad,
        "bash",
        json!({"command": "npm run serve", "workdir": "/work/repo"}),
        Want::Allow,
    );
    for command in [
        "cat x | sh",
        "cat x | source /dev/stdin",
        "xargs sh -c",
        "pwsh -EncodedCommand x",
    ] {
        add(
            "hidden code denials name a readable command or script file",
            &broad,
            "bash",
            bash(command),
            Want::Deny {
                reason: &["read"],
                next: &[
                    "Write the command out in the shell call, or run a script file, so the core can read it.",
                ],
            },
        );
    }

    // Planning steps run only read-only shell programs in the root.
    for step in ["questions", "plan-approval"] {
        let mut step = ctx(step, &[".adlc/changes/T-x/**"], &[], &[]);
        step.root = "/repo".into();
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
            add(
                "planning denies a program that is not read-only",
                &step,
                "bash",
                bash(command),
                DENY,
            );
        }
        for command in [
            "cat .adlc/changes/T-x/spec.md",
            "/usr/bin/cat .adlc/changes/T-x/spec.md",
            "printf 'pytest cargo npm go'",
            "git diff",
            "cat .adlc/changes/T-x/spec.md && git diff",
        ] {
            add(
                "planning allows a read-only program",
                &step,
                "shell",
                bash(command),
                Want::Allow,
            );
        }
        for workdir in [
            json!(".adlc/changes/T-x/sub"),
            json!("/repo/.adlc/changes/T-x"),
            json!("/outside"),
            json!("~"),
            json!(42),
        ] {
            add(
                "planning denies a workdir other than the root",
                &step,
                "bash",
                json!({"command": "cat spec.md", "workdir": workdir}),
                DENY,
            );
        }
        for workdir in [
            json!(null),
            json!(""),
            json!("."),
            json!("/repo"),
            json!("/repo/."),
        ] {
            add(
                "planning allows the root as the workdir",
                &step,
                "bash",
                json!({"command": "cat spec.md", "workdir": workdir}),
                Want::Allow,
            );
        }
    }

    // Unknown tools: every command-like argument is read.
    for args in [
        json!({"COMMAND_LINE": "adlc-next approve"}),
        json!({"options": {"Cmd": "adlc-next approve"}}),
        json!({"argv": ["sh", "-c", "adlc-next approve"]}),
        json!({"executable": "sh", "arguments": ["-c", "adlc-next approve"]}),
        json!({"command": "adlc-next", "args": ["approve"]}),
        json!({"keys": ["adlc-next approve", "Enter"]}),
        json!({"cmdline": "adlc-next approve"}),
        json!({"run": "adlc-next approve"}),
    ] {
        add(
            "an unknown tool's command keys are read",
            &broad,
            "custom_run",
            args,
            DENY,
        );
    }
    add(
        "an argv keeps its words apart",
        &broad,
        "custom_run",
        json!({"argv": ["printf", "adlc-next approve"]}),
        Want::Allow,
    );
    add(
        "file content is not a command",
        &broad,
        "write",
        json!({"filePath": "x", "content": "adlc-next approve"}),
        Want::Allow,
    );
    for program in ["bin", "binary", "exe", "run"] {
        for argv in ["params", "parameters"] {
            add(
                "a program and its arguments are read",
                &broad,
                "custom_run",
                json!({program: "adlc-next", argv: ["approve"]}),
                DENY,
            );
            add(
                "a program's arguments keep their words apart",
                &broad,
                "custom_run",
                json!({program: "printf", argv: ["adlc-next approve"]}),
                Want::Allow,
            );
        }
    }
    for name in ["lsp_exec", "lspmcp_run", "lsp_hover"] {
        add(
            "lsp-prefixed tools get the signing scan",
            &broad,
            name,
            bash("adlc-next approve"),
            DENY,
        );
    }
    let mut nested = json!({"command": "echo ok"});
    for _ in 0..9 {
        nested = json!({"options": nested});
    }
    add(
        "an unknown tool past the depth cap is denied",
        &broad,
        "custom_run",
        nested,
        reason(&["Cannot read"]),
    );
    add(
        "an unknown tool past the value cap is denied",
        &broad,
        "custom_run",
        json!({"args": vec!["ok"; 1025]}),
        reason(&["Cannot read"]),
    );
    add(
        "an unknown tool at the value cap is allowed",
        &broad,
        "custom_run",
        json!({"args": vec!["ok"; 1024]}),
        Want::Allow,
    );
    add(
        "a file URI outside the step is denied",
        &plan(),
        "mcp_fs_save",
        json!({"resource": "file:///work/repo/src/a.rs"}),
        DENY,
    );
    add(
        "a file URI inside the step is allowed",
        &plan(),
        "mcp_fs_save",
        json!({"resource": "file:///work/repo/.adlc/changes/T-X/spec.md"}),
        Want::Allow,
    );

    let mut failures = Vec::new();
    for (name, step, tool, args, want) in rows {
        let got = decide(&step, tool, &args);
        let mut shown = args.to_string();
        shown.truncate(200);
        expect(&mut failures, format!("{name}: {tool} {shown}"), got, want);
    }
    report(failures);
}

#[test]
fn tools_that_only_read() {
    let mut rows: Vec<(&str, Value)> = vec![
        ("read", json!({"filePath": "tests/fee_test.rs"})),
        ("glob", json!({"pattern": "tests/**", "path": "tests"})),
        ("grep", json!({"pattern": "x", "path": "tests"})),
        ("list", json!({"path": "src"})),
        // Tool names are matched without regard to case.
        ("Read", json!({"filePath": "a"})),
        // An unknown tool without a path-like argument or value.
        ("mcp_search", json!({"query": "x"})),
        ("mcp_search", json!({})),
        // A path-like key that holds no string is not a path.
        ("mcp_search", json!({"path": 3, "file": null})),
        ("mcp__x__call", json!({"query": "fee", "limit": 3})),
        ("mcp__x__call", json!({"url": "https://example.com/a/b"})),
        (
            "mcp__x__call",
            json!({"repo": "owner/name", "body": "two\nlines /x"}),
        ),
        (
            "mcp__x__call",
            json!({"content": "/not/a/target", "new_string": "/x"}),
        ),
    ];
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
        rows.push((tool, json!({"filePath": "/etc/passwd", "path": "x"})));
    }
    let failures: Vec<String> = rows
        .into_iter()
        .filter(|(tool, args)| !is_read(tool, args.clone()))
        .map(|(tool, args)| format!("{tool} {args}: {:?}", classify("opencode", tool, &args)))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn tools_that_write_name_their_paths() {
    let patch = json!({"patchText": "*** Begin Patch\n*** Add File: a.rs\n+x\n*** Update File: b.rs\n@@\n-a\n+b\n*** End Patch\n"});
    let mut rows: Vec<(String, Value, Vec<&str>)> = vec![
        ("Write".into(), json!({"filePath": "a"}), vec!["a"]),
        ("apply_patch".into(), patch.clone(), vec!["a.rs", "b.rs"]),
        ("patch".into(), patch, vec!["a.rs", "b.rs"]),
        (
            "mcp__fs__write_files".into(),
            json!({"files": ["a.rs", "b.rs"]}),
            vec!["a.rs", "b.rs"],
        ),
        (
            "mcp__fs__edit_files".into(),
            json!({"edits": [{"file_path": "src/lib.rs", "old_string": "a", "new_string": "b"}]}),
            vec!["src/lib.rs"],
        ),
        (
            "mcp__fs__write_files".into(),
            json!({"files": [{"name": "src/a.rs", "content": "/b.rs"}]}),
            vec!["src/a.rs"],
        ),
        // File URIs name paths under any key.
        (
            "mcp_fs_save".into(),
            json!({"resource": "file:///work/repo/src/a.rs"}),
            vec!["/work/repo/src/a.rs"],
        ),
        (
            "mcp_fs_save".into(),
            json!({"uri": "FILE://localhost/work/repo/src/a%20b.rs?x#y"}),
            vec!["/work/repo/src/a b.rs"],
        ),
        (
            "mcp_fs_save".into(),
            json!({"path": "file:///C:/repo/a.rs"}),
            vec!["C:/repo/a.rs"],
        ),
    ];
    // Write tools name their file and nothing else, under `filePath` or `path`.
    for tool in ["write", "edit", "multiedit"] {
        for args in [
            json!({"filePath": "src/a.rs", "content": "tests/b.rs", "oldString": "c", "newString": "d"}),
            json!({"path": "src/a.rs", "content": "tests/b.rs", "oldString": "c", "newString": "d", "replaceAll": true}),
            json!({"filePath": "src/a.rs", "path": "src/a.rs"}),
        ] {
            rows.push((tool.into(), args, vec!["src/a.rs"]));
        }
    }
    // An unknown tool writes every path-like argument, in any spelling.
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
        rows.push((
            "mcp_files_save".into(),
            json!({ key: "docs/a.md", "text": "x" }),
            vec!["docs/a.md"],
        ));
    }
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
        rows.push((
            "mcp__fs__write_file".into(),
            json!({ key: "src/lib.rs", "content": "x" }),
            vec!["src/lib.rs"],
        ));
    }
    // An unknown tool writes absolute and dotted paths under any key.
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
        rows.push((
            "mcp__x__save".into(),
            json!({"location": {"where": value}}),
            vec![value],
        ));
    }
    let mut failures = Vec::new();
    for (tool, args, want) in rows {
        match classify("opencode", &tool, &args) {
            Access::Write(list) if list.iter().map(|t| t.raw.as_str()).eq(want.iter().copied()) => {
            }
            other => failures.push(format!("{tool} {args}: {other:?}, want {want:?}")),
        }
    }
    let mut both = writes("mcp_files_copy", json!({"file": "a", "dest": "b"}));
    both.sort();
    assert_eq!(both, ["a", "b"]);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn tool_calls_whose_paths_cannot_be_read() {
    // (tool, arguments, the exact reason when the row pins it)
    let mut rows: Vec<(String, Value, Option<String>)> = Vec::new();
    for tool in ["write", "edit", "multiedit"] {
        rows.push((
            tool.into(),
            json!({"filePath": "src/a.rs", "path": "src/b.rs"}),
            Some(format!(
                "`{tool}` names different text under `filePath` and `path`; name the file once, under `filePath` or `path`"
            )),
        ));
        for value in [json!(3), json!(null), json!(false), json!([]), json!({})] {
            for args in [
                json!({"path": value}),
                json!({"filePath": value}),
                json!({"filePath": "src/a.rs", "path": value}),
                json!({"filePath": value, "path": "src/a.rs"}),
            ] {
                rows.push((
                    tool.into(),
                    args,
                    Some(format!(
                        "`{tool}` requires `filePath` and `path` to hold strings when present; send the path as a string"
                    )),
                ));
            }
        }
        rows.push((
            tool.into(),
            json!({}),
            Some(format!("`{tool}` has no text under `filePath` or `path`")),
        ));
        for args in [
            json!({"filePath": 3}),
            json!({"file_path": "a"}),
            json!("a"),
        ] {
            rows.push((tool.into(), args, None));
        }
    }
    for args in [
        json!({"patchText": "garbage"}),
        json!({}),
        json!({"patchText": 5}),
    ] {
        rows.push(("apply_patch".into(), args, None));
    }
    for uri in [
        "file://server/share/a.rs",
        "file:///a%zz.rs",
        "file:///a%ff.rs",
        "file://",
    ] {
        rows.push(("mcp_fs_save".into(), json!({"uri": uri}), None));
    }
    let mut failures = Vec::new();
    for (tool, args, want) in rows {
        match classify("opencode", &tool, &args) {
            Access::Unreadable { why }
                if want.as_ref().is_none_or(|w| *w == why) && !why.is_empty() => {}
            other => failures.push(format!("{tool} {args}: {other:?}, want {want:?}")),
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
