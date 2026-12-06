//! Reviewed scan cases keep rule-specific reasons and next actions.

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
        scratchpad: None,
    }
}

#[test]
fn runner_parameter_denials_explain_how_to_write_the_value() {
    for command in [
        "cargo build --target-dir $TMPDIR",
        "cargo build --target-dir ${1:-/tmp/o}",
        "CARGO_TARGET_DIR=${1:-/tmp/o} cargo build",
        "go test -c -o ${1:-.git/hooks/pre-commit} ./pkg",
    ] {
        let Decision::Deny { reason, next } =
            decide(&context(), "bash", &json!({"command": command}))
        else {
            panic!("allowed {command}");
        };
        assert!(reason.contains("variable"), "{command}: {reason}");
        assert_eq!(
            next,
            "Write the variable's value out in the command, such as `--target-dir target/other`.",
            "{command}"
        );
    }
}

#[test]
fn bare_pytest_in_git_uses_the_folder_denial() {
    for args in [
        json!({"command": "pytest", "workdir": ".git"}),
        json!({"command": "cd .git && pytest"}),
    ] {
        let Decision::Deny { reason, .. } = decide(&context(), "bash", &args) else {
            panic!("allowed {args}");
        };
        assert!(
            reason.contains("runs from the frozen .git directory `.git`"),
            "{reason}"
        );
    }
}

#[test]
fn cargo_binstall_is_unknown_but_other_plugins_remain_runners() {
    let mut ctx = context();
    ctx.may_write = vec!["src/**".into()];
    for command in [
        "cargo binstall sample-tool",
        "cargo +stable --locked binstall sample-tool",
    ] {
        assert!(
            matches!(decide(&ctx, "bash", &json!({"command": command})), Decision::Deny { reason, .. } if reason.contains("Cannot find what")),
            "{command}"
        );
    }
    assert_eq!(
        decide(&ctx, "bash", &json!({"command": "cargo sample-plugin"})),
        Decision::Allow
    );
}

#[test]
fn folder_transfer_denial_names_the_worktree_root() {
    let mut ctx = context();
    ctx.frozen.clear();
    let Decision::Deny { reason, .. } = decide(&ctx, "bash", &json!({"command": "cp -r tpl/. ."}))
    else {
        panic!("allowed a folder copy into the root");
    };
    assert!(reason.contains("The repository root"), "{reason}");
    assert!(!reason.contains("``"), "{reason}");
}
