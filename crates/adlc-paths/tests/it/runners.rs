//! Known runners keep their visible paths and working folders in the worktree.

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context() -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        protected: vec!["".into(), ".git".into(), ".git/adlc-next/**".into()],
        harness_owned: vec![],
        scratchpad: None,
    }
}

#[test]
fn git_directory_denials_use_runner_checks() {
    for command in [
        "pytest --basetemp=.git/adlc-next",
        "go test -c -o .git/hooks/pre-commit ./pkg",
    ] {
        let Decision::Deny { reason, next } =
            decide(&context(), "bash", &json!({"command": command}))
        else {
            panic!("allowed {command}");
        };
        assert!(reason.contains(".git"), "{command}: {reason}");
        assert_eq!(
            next,
            "Keep the runner's paths and folder out of `.git`, such as `--target-dir target/other`.",
            "{command}"
        );
    }
    // A variable may name a place outside the worktree, where the runner may write.
    for command in [
        "cargo test $1",
        "cargo test $?",
        "RUST_LOG=debug cargo test",
        "cargo build --target-dir $TMPDIR",
        "cargo build --target-dir=${TMPDIR:-/x}",
        "CARGO_TARGET_DIR=$TMPDIR cargo build",
        "cargo build --target-dir \"$T\"",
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
fn runner_final_globs_may_follow_a_link_out_of_the_worktree() {
    let scratch = adlc_conformance::fixture::Scratch::temp("runner-final-glob");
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
        "cargo build --target-dir t*",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}

#[test]
fn runner_denials_name_the_program_and_the_next_action() {
    for (program, command) in [
        ("cargo", "CARGO_TARGET_DIR=.git/t cargo build"),
        ("cargo", "cargo build --target-dir=.git/t"),
        ("cargo", "cargo run -- .git/x"),
        ("pnpm", "pnpm run gen -- --out .git/x"),
        ("yarn", "yarn test --out:.git/x"),
        ("go", "go test -coverprofile=.git/c ./..."),
        ("pytest", "pytest --junitxml=../other/.git/r.xml"),
    ] {
        let decision = decide(&context(), "bash", &json!({"command": command}));
        let Decision::Deny { reason, next } = decision else {
            panic!("allowed {command}");
        };
        assert!(reason.starts_with(&format!("`{program}` ")), "{reason}");
        assert!(
            reason.contains("step `build` never writes in `.git`"),
            "{reason}"
        );
        assert_eq!(
            next,
            "Keep the runner's paths and folder out of `.git`, such as `--target-dir target/other`."
        );
    }
}

#[test]
fn runner_workdirs_may_be_outside_the_worktree_but_not_in_git() {
    let mut ctx = context();
    for narrow in [false, true] {
        if narrow {
            ctx.may_write = vec!["src/**".into()];
        }
        for workdir in ["/outside", "../outside", "~/work", "$HOME"] {
            assert_eq!(
                decide(
                    &ctx,
                    "bash",
                    &json!({"command": "cargo build", "workdir": workdir}),
                ),
                Decision::Allow,
                "{workdir}"
            );
        }
        for command in ["cd /outside && cargo build", "cd /outside; cargo build"] {
            assert_eq!(
                decide(&ctx, "bash", &json!({"command": command})),
                Decision::Allow,
                "{command}"
            );
        }
        let decision = decide(
            &ctx,
            "bash",
            &json!({"command": "cargo build", "workdir": ".git"}),
        );
        assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    }
}

#[test]
fn runner_words_may_name_places_outside_the_worktree() {
    for command in [
        "cargo build --target-dir $'/x'",
        "cargo build --target-dir $'..'/x",
        "CARGO_TARGET_DIR=$\"/x\" cargo build",
        "cargo build --config 'build.target-dir=\"../x\"'",
        "cargo build --config 'build.target-dir=\"/x\"'",
        "PYTEST_ADDOPTS=\"--basetemp /x\" pytest",
        "GOFLAGS='-o /x' go test ./...",
        "CARGO_TARGET_DIR=$'/x' /usr/bin/cargo build",
    ] {
        for narrow in [false, true] {
            let mut ctx = context();
            ctx.protected.clear();
            if narrow {
                ctx.may_write = vec!["src/**".into()];
            }
            assert_eq!(
                decide(&ctx, "bash", &json!({"command": command})),
                Decision::Allow,
                "{command}"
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
fn non_system_executables_stay_unknown_in_a_narrow_step() {
    let ctx = StepContext {
        may_write: vec!["src/**".into()],
        ..context()
    };
    let decision = decide(
        &ctx,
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
        "for i in 1 2 3; do cargo nextest run -p package filter; done",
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
        r"cargo build --target-dir $'\x2fx'",
        r"cargo build --target-dir $'\057x'",
        r"CARGO_TARGET_DIR=$'\x2fx' cargo build",
        "RUSTFLAGS=-o.git/x cargo build",
        "RUSTFLAGS='-v -o.git/x' cargo build",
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
                reason.contains("never writes in `.git`"),
                "{command}: {reason}"
            );
        }
    }
}

#[test]
fn lockfile_installs_run_with_protected_files_and_in_narrow_steps() {
    let protected = StepContext {
        protected: vec!["tests/fee_test.rs".into()],
        ..context()
    };
    let narrow = StepContext {
        step: "test-first".into(),
        may_write: vec!["tests/**".into()],
        protected: vec![],
        ..context()
    };
    for ctx in [&protected, &narrow] {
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
        protected: vec!["tests/fee_test.rs".into()],
        ..context()
    };
    for args in [
        json!({"command": "npm ci --prefix .git/other"}),
        json!({"command": "npm ci", "workdir": ".git"}),
    ] {
        let Decision::Deny { reason, next } = decide(&ctx, "bash", &args) else {
            panic!("allowed {args}");
        };
        assert!(reason.starts_with("`npm` "), "{args}: {reason}");
        assert_eq!(
            next,
            "Keep the runner's paths and folder out of `.git`, such as `--target-dir target/other`.",
            "{args}"
        );
    }
    assert_eq!(
        decide(
            &ctx,
            "bash",
            &json!({"command": "npm ci --prefix ../other"})
        ),
        Decision::Allow
    );
}
