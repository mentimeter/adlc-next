//! Broad steps still keep unknown shell commands inside the worktree.

use adlc_paths::decide::{Decision, StepContext, decide};
use adlc_paths::shell::{ShellTargets, targets};
use serde_json::json;

fn context() -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/work/repo".into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        frozen: vec![],
        harness_owned: vec![".harness/scratch/**".into()],
    }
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
        assert!(matches!(
            targets(command, None),
            ShellTargets::Unknown { .. }
        ));
        assert_eq!(
            decide(&context(), "bash", &json!({"command":command})),
            Decision::Allow,
            "{command}"
        );
    }
    for command in ["npm test", "cargo build", "npm test > /dev/null 2>&1"] {
        assert!(matches!(targets(command, None), ShellTargets::Known(_)));
        assert_eq!(
            decide(&context(), "bash", &json!({"command":command})),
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
    for command in ["python3 -c 1", "python3 gen.py --out ../notes.txt"] {
        let Decision::Deny { reason, next } = decide(&ctx, "bash", &json!({"command":command}))
        else {
            panic!("allowed {command}");
        };
        assert!(reason.contains("may write only src/**"));
        assert!(next.contains("Use write, edit or apply_patch"));
    }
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
    assert_eq!(
        decide(
            &context(),
            "custom",
            &json!({"command":"ln -s .. up", "workdir":"/outside"})
        ),
        Decision::Allow
    );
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
    use adlc_conformance::fixture::materialise_paths;
    use adlc_paths::conformance::tool_before_reply;
    let mut input = json!({
        "id":"existing-link",
        "fixture":{"dirs":["repo","outside"],"symlinks":[{"path":"repo/up","target":".."}]},
        "context":{"harness":"opencode","step":"build","root":"{fixture}/repo","mayWrite":["**"],"frozen":[],"harnessOwned":[".harness/scratch/**"]},
        "request":{"tool":"bash","args":{"command":"echo hi > up/outside/secre[t]"}}
    });
    let _fixture = materialise_paths(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")),
        &mut input,
    )
    .unwrap();
    let reply = tool_before_reply(&input);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert_eq!(
        reply["next"],
        "Run the commands separately, or without bash -c."
    );
}
