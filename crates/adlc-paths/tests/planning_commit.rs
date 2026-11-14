use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

#[test]
fn windows_planning_commits_deny_unquoted_backslashes() {
    for step in ["plan", "questions", "plan-approval"] {
        let ctx = StepContext {
            harness: "opencode".into(),
            root: "C:/work/repo".into(),
            step: step.into(),
            may_write: vec![".adlc/changes/T-x/**".into()],
            frozen: vec![".adlc/changes/T-x/ticket.json".into()],
            harness_owned: vec![],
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
            frozen: vec![],
            harness_owned: vec![],
        };
        for command in [
            "git add -- .adlc/changes/T-x",
            "git add -- .adlc/changes/T-x/ticket.json .adlc/changes/T-x/spec.md",
            "git commit -m 'Plan files' -- .adlc/changes/T-x",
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
            "git add -- .adlc/changes/T-x; true",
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
