//! Re-reviewed shell expansions preserve paths, redirects and literal patterns.

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context() -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec![],
        harness_owned: vec![],
    }
}

#[test]
fn bracket_suffixes_cannot_hide_git() {
    for command in [
        "cargo build --target-dir .gi[]t]/hooks",
        "go test -c -o .gi[]t]/hooks/pre-commit ./pkg",
        "pytest --basetemp=.gi[]t]/x",
        "rm -rf .gi[]t]",
        "echo x > .gi[]t]/hooks/pre-commit",
        "python3 gen.py .g[[:alpha:]]t/x",
    ] {
        let Decision::Deny { reason, .. } =
            decide(&context(), "bash", &json!({"command": command}))
        else {
            panic!("allowed {command}");
        };
        assert!(reason.contains("frozen .git"), "{command}: {reason}");
    }
}

#[test]
fn glob_environment_changes_fail_closed() {
    for command in [
        "shopt -s dotglob; rm -rf *",
        "GLOBIGNORE=x; rm -rf *",
        "export GLOBIGNORE; rm -rf *",
    ] {
        let Decision::Deny { reason, .. } =
            decide(&context(), "bash", &json!({"command": command}))
        else {
            panic!("allowed {command}");
        };
        assert!(
            reason.contains("dotglob") || reason.contains("GLOBIGNORE"),
            "{reason}"
        );
    }
}

#[test]
fn fd_redirects_do_not_end_cd_or_supply_its_folder() {
    for redirect in [
        "2>&1",
        ">/dev/null 2>&1",
        "&>/dev/null",
        "&>>/dev/null",
        ">&2",
        "2>&-",
    ] {
        let command = format!("cd {redirect} src && python3 gen.py out.txt");
        assert_eq!(
            decide(&context(), "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
    for command in [
        "cd 2>&1; echo hi > out.txt",
        "cd {fd}>log; echo hi > out.txt",
    ] {
        let Decision::Deny { reason, .. } =
            decide(&context(), "bash", &json!({"command": command}))
        else {
            panic!("allowed {command}");
        };
        assert!(reason.contains("home folder"), "{command}: {reason}");
    }
}

#[test]
fn glued_windows_drive_values_stay_whole() {
    let mut ctx = context();
    ctx.root = r"C:\work\repo".into();
    for command in [
        "cargo build --target-dir=D:x",
        "cargo build --target-dir=C:..x",
        "pytest --basetemp=D:x",
        "python3 gen.py --out=C:x",
    ] {
        let Decision::Deny { reason, .. } = decide(&ctx, "bash", &json!({"command": command}))
        else {
            panic!("allowed {command}");
        };
        assert!(reason.contains("drive-relative"), "{command}: {reason}");
    }
}

#[test]
fn literal_git_globs_are_not_expanded() {
    for command in [
        "pytest --ignore-glob='.*'",
        "cargo test -- '.*'",
        "npm run lint -- --ignore-pattern '.git*'",
        "cargo build --target-dir \".g*\"",
        r"cargo build --target-dir .g\*",
        "zip -r out.zip . -x '.git*'",
        "rsync --exclude '.git*'",
    ] {
        assert_eq!(
            decide(&context(), "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
    for command in [
        "cargo build --target-dir .g*",
        "rsync --exclude '.git*' .g*",
    ] {
        assert!(
            matches!(
                decide(&context(), "bash", &json!({"command": command})),
                Decision::Deny { .. }
            ),
            "{command}"
        );
    }
    for command in ["pytest --ignore='.git'", "cargo test -- .git"] {
        assert!(
            matches!(
                decide(&context(), "bash", &json!({"command": command})),
                Decision::Deny { .. }
            ),
            "{command}"
        );
    }
}

#[cfg(unix)]
#[test]
fn bracket_suffixes_find_outside_links_but_runner_literals_do_not_expand() {
    let scratch =
        adlc_conformance::fixture::Scratch::new(&std::env::temp_dir(), "rereview-globs").unwrap();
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
        "python3 gen.py ou[]t]/x",
        "python3 gen.py o[[:alpha:]]t/x",
        "cargo build --target-dir ou[]t]",
        "cargo build --target-dir o[[:alpha:]]t/x",
    ] {
        assert!(
            matches!(
                decide(&ctx, "bash", &json!({"command": command})),
                Decision::Deny { .. }
            ),
            "{command}"
        );
    }
    for command in [
        "cargo build --target-dir 'o?t'",
        r"cargo build --target-dir o\?t",
        "cargo build --target-dir 'o*/x'",
    ] {
        assert_eq!(
            decide(&ctx, "bash", &json!({"command": command})),
            Decision::Allow,
            "{command}"
        );
    }
}
