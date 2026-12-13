//! A push passes in every step, unless it may force or writes a certificate ref (contract
//! section 8, "`git push`").

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn ctx(step: &str, may_write: &[&str], protected: &[&str]) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/repo".into(),
        step: step.into(),
        may_write: may_write.iter().map(|path| (*path).into()).collect(),
        protected: protected.iter().map(|path| (*path).into()).collect(),
        harness_owned: vec![],
        scratchpad: None,
    }
}

#[test]
fn a_push_passes_unless_it_may_force_or_writes_a_certificate_ref() {
    for ctx in [
        ctx("build", &["**"], &["tests/a.rs"]),
        ctx("test-first", &["tests/**"], &[]),
        ctx("questions", &[".adlc/changes/T-x/**"], &[]),
    ] {
        for command in [
            "git push origin HEAD",
            "git push -u origin HEAD",
            "git push --quiet --set-upstream origin HEAD",
            "git push origin HEAD -q",
            "git push",
            "git push origin",
            "git push upstream HEAD",
            "git push origin main",
            "git push origin HEAD:main",
            "git push --delete origin old",
            "git push --tags origin HEAD",
        ] {
            assert_eq!(
                decide(&ctx, "bash", &json!({"command": command})),
                Decision::Allow,
                "{}: {command}",
                ctx.step
            );
        }
        for command in [
            "git push origin +HEAD",
            "git push --force origin HEAD",
            "git push -f origin HEAD",
            "git push -uf origin HEAD",
            "git push --force-with-lease origin HEAD",
            "git push --mirror origin",
            "git push origin HEAD HEAD:refs/adlc/x",
            "git push origin HEAD:refs/adlc/cert/T-x",
            "B=HEAD; git push origin $B",
            "git push origin \"$(echo HEAD)\"",
        ] {
            assert!(
                matches!(
                    decide(&ctx, "bash", &json!({"command": command})),
                    Decision::Deny { .. }
                ),
                "{}: {command}",
                ctx.step
            );
        }
    }
}
