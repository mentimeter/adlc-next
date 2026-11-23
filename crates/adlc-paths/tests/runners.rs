//! Known runners keep their visible paths and working folders in the worktree.

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context() -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec!["".into(), ".git".into(), ".git/adlc-next/**".into()],
        harness_owned: vec![],
    }
}

#[test]
fn git_directory_and_named_variable_denials_use_runner_checks() {
    for (command, marker) in [
        ("pytest --basetemp=.git/adlc-next", ".git"),
        ("go test -c -o .git/hooks/pre-commit ./pkg", ".git"),
        ("cargo build --target-dir $TMPDIR", "variable"),
        ("cargo build --target-dir=${TMPDIR:-/x}", "variable"),
        ("CARGO_TARGET_DIR=$TMPDIR cargo build", "variable"),
        ("cargo build --target-dir \"$T\"", "variable"),
    ] {
        let Decision::Deny { reason, next } =
            decide(&context(), "bash", &json!({"command": command}))
        else {
            panic!("allowed {command}");
        };
        assert!(reason.contains(marker), "{command}: {reason}");
        let expected = if marker == "variable" {
            "Write the variable's value out in the command, such as `--target-dir target/other`."
        } else {
            "Keep the runner's paths and folder inside the worktree, such as `--target-dir target/other`."
        };
        assert_eq!(next, expected, "{command}");
    }
    for command in [
        "cargo test $1",
        "cargo test $?",
        "RUST_LOG=debug cargo test",
    ] {
        assert_eq!(
            decide(&context(), "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[cfg(unix)]
#[test]
fn runner_final_glob_denials_name_the_runner() {
    let scratch =
        adlc_conformance::fixture::Scratch::new(&std::env::temp_dir(), "runner-final-glob")
            .unwrap();
    std::fs::create_dir(scratch.path.join("repo")).unwrap();
    std::fs::create_dir(scratch.path.join("outside")).unwrap();
    std::os::unix::fs::symlink("../outside", scratch.path.join("repo/out")).unwrap();
    let mut ctx = context();
    ctx.root = scratch
        .path
        .join("repo")
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .into();
    for command in [
        "cargo build --target-dir o*",
        "cargo build --target-dir o?t",
    ] {
        let Decision::Deny { reason, next } = decide(&ctx, "bash", &json!({"command": command}))
        else {
            panic!("allowed {command}");
        };
        assert!(reason.starts_with("`cargo` "), "{reason}");
        assert!(reason.contains("not known to be inside"), "{reason}");
        assert!(next.starts_with("Keep the runner's paths"), "{next}");
    }
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command": "cargo build --target-dir t*"})
        ),
        Decision::Allow
    );
}

#[test]
fn runner_denials_name_the_program_and_the_next_action() {
    for (program, command) in [
        ("cargo", "CARGO_TARGET_DIR=/outside/t cargo build"),
        ("cargo", "cargo build --target-dir=/outside/t"),
        ("cargo", "cargo run -- ../x"),
        ("pnpm", "pnpm run gen -- --out ../x"),
        ("yarn", "yarn test --out:../x"),
        ("go", "go test -coverprofile=/outside/c ./..."),
        ("pytest", "pytest --junitxml=/outside/r.xml"),
    ] {
        let decision = decide(&context(), "bash", &json!({"command": command}));
        let Decision::Deny { reason, next } = decision else {
            panic!("allowed {command}");
        };
        assert!(reason.starts_with(&format!("`{program}` ")), "{reason}");
        assert!(
            reason.contains("step `build` may write only inside the worktree"),
            "{reason}"
        );
        assert_eq!(
            next,
            "Keep the runner's paths and folder inside the worktree, such as `--target-dir target/other`."
        );
    }
}

#[test]
fn runner_workdirs_are_checked_in_narrow_and_frozen_steps() {
    let mut ctx = context();
    for narrow in [false, true] {
        if narrow {
            ctx.may_write = vec!["src/**".into()];
        }
        for workdir in ["/outside", "../outside", "~/work", "$HOME"] {
            let decision = decide(
                &ctx,
                "bash",
                &json!({"command": "cargo build", "workdir": workdir}),
            );
            assert!(
                matches!(decision, Decision::Deny { .. }),
                "{workdir}: {decision:?}"
            );
        }
        for command in [
            "cd /outside && cargo build",
            "cd /outside; cargo build",
            "cd /outside || cargo build",
        ] {
            let decision = decide(&ctx, "bash", &json!({"command": command}));
            assert!(
                matches!(decision, Decision::Deny { .. }),
                "{command}: {decision:?}"
            );
        }
    }
}
#[test]
fn reviewed_runner_words_keep_the_broad_path_checks() {
    for command in [
        "cargo build --target-dir $'/x'",
        "cargo build --target-dir $'..'/x",
        "CARGO_TARGET_DIR=$\"/x\" cargo build",
        "cargo build --config 'build.target-dir=\"../x\"'",
        "cargo build --config 'build.target-dir=\"/x\"'",
        "PYTEST_ADDOPTS=\"--basetemp /x\" pytest",
        "GOFLAGS='-o /x' go test ./...",
        "cargo build --config 'build.target-dir=.\"\"./x'",
        "CARGO_TARGET_DIR=$'/x' /usr/bin/cargo build",
    ] {
        for narrow in [false, true] {
            let mut ctx = context();
            ctx.frozen.clear();
            if narrow {
                ctx.may_write = vec!["src/**".into()];
            }
            let decision = decide(&ctx, "bash", &json!({"command": command}));
            assert!(
                matches!(decision, Decision::Deny { .. }),
                "{command}: {decision:?}"
            );
        }
    }
}

#[test]
fn executable_paths_are_not_runner_write_paths() {
    for command in [
        "/usr/bin/cargo build",
        "CARGO_TARGET_DIR=target/x /usr/bin/cargo build",
    ] {
        assert_eq!(
            decide(&context(), "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn non_system_executables_stay_unknown() {
    let decision = decide(
        &context(),
        "bash",
        &json!({"command": "MODE=fast /tools/release=v1/cargo build"}),
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
}

#[test]
fn splitting_runner_words_does_not_add_link_or_cdpath_detection() {
    for command in [
        "cargo test 'ln symlink CDPATH'",
        "cargo test --config 'mode=\"production\"'",
        "PYTEST_ADDOPTS='-q --capture=no' pytest",
        "GOFLAGS='-v' go test ./... -run 'Test/a..b'",
        "cargo test '$?' '$1'",
    ] {
        assert_eq!(
            decide(&context(), "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}
#[test]
fn ordinary_runner_filters_are_not_split_on_whitespace() {
    for command in [
        "npm test -- -t \"GET /api/users\"",
        "pytest -k \"test_x and not /tmp\"",
        "pytest -k \"not slow and not ~x\"",
        "cargo test -- --skip \"foo ~bar\"",
        "cargo test 'a ..'",
        r"cargo run -- --config 'value=some\thing'",
        r"cargo test '$\x2fx'",
        r"cargo test '$' '\x2fx'",
    ] {
        assert_eq!(
            decide(&context(), "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn runner_option_values_check_glued_and_escaped_paths() {
    for command in [
        "RUSTFLAGS=-o/x cargo build",
        "RUSTFLAGS='-v -o/x' cargo build",
        r"PYTEST_ADDOPTS='--basetemp \/x' pytest",
        r"PYTEST_ADDOPTS='--basetemp .\./x' pytest",
        r#"cargo build --config 'build.target-dir="\u002fx"'"#,
        r#"cargo build --config='build.target-dir="\u002fx"'"#,
        r"cargo build --target-dir $'\x2fx'",
        r"cargo build --target-dir $'\057x'",
        r"CARGO_TARGET_DIR=$'\x2fx' cargo build",
    ] {
        for narrow in [false, true] {
            let mut ctx = context();
            if narrow {
                ctx.may_write = vec!["src/**".into()];
            }
            let decision = decide(&ctx, "bash", &json!({"command": command}));
            let Decision::Deny { reason, .. } = decision else {
                panic!("allowed {command}");
            };
            assert!(
                reason.contains("may write only inside the worktree"),
                "{command}: {reason}"
            );
        }
    }
}

#[test]
fn lockfile_installs_run_with_frozen_files_and_in_narrow_steps() {
    let frozen = StepContext {
        frozen: vec!["tests/fee_test.rs".into()],
        ..context()
    };
    let narrow = StepContext {
        step: "test-first".into(),
        may_write: vec!["tests/**".into()],
        frozen: vec![],
        ..context()
    };
    for ctx in [&frozen, &narrow] {
        assert_eq!(
            decide(ctx, "bash", &json!({"command": "npm ci"})),
            Decision::Allow,
            "{}",
            ctx.step
        );
    }
}

#[test]
fn lockfile_installs_keep_the_runner_path_checks() {
    let ctx = StepContext {
        frozen: vec!["tests/fee_test.rs".into()],
        ..context()
    };
    for args in [
        json!({"command": "npm ci --prefix ../other"}),
        json!({"command": "npm ci", "workdir": "/outside"}),
    ] {
        let Decision::Deny { reason, next } = decide(&ctx, "bash", &args) else {
            panic!("allowed {args}");
        };
        assert!(reason.starts_with("`npm` "), "{args}: {reason}");
        assert_eq!(
            next,
            "Keep the runner's paths and folder inside the worktree, such as `--target-dir target/other`.",
            "{args}"
        );
    }
}
