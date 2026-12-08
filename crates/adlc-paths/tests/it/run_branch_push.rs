//! A plain push of the checked-out branch passes in a step that limits its writes (contract
//! section 8, "`git push`", #1588). Every other push form keeps its denial.

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn ctx(step: &str, may_write: &[&str], frozen: &[&str]) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: "/repo".into(),
        step: step.into(),
        may_write: may_write.iter().map(|path| (*path).into()).collect(),
        frozen: frozen.iter().map(|path| (*path).into()).collect(),
        harness_owned: vec![],
        scratchpad: None,
    }
}

#[test]
fn only_a_plain_push_of_head_to_origin_passes() {
    for ctx in [
        ctx("build", &["**"], &["tests/a.rs"]),
        ctx("test-first", &["tests/**"], &[]),
    ] {
        for command in [
            "git push origin HEAD",
            "git push -u origin HEAD",
            "git push --quiet --set-upstream origin HEAD",
            "git push origin HEAD -q",
        ] {
            assert!(
                matches!(
                    decide(&ctx, "bash", &json!({"command": command})),
                    Decision::Allow
                ),
                "{}: {command}",
                ctx.step
            );
        }
        for command in [
            "git push",
            "git push origin",
            "git push upstream HEAD",
            "git push origin main",
            "git push origin HEAD:main",
            "git push origin +HEAD",
            "git push --force origin HEAD",
            "git push -f origin HEAD",
            "git push --force-with-lease origin HEAD",
            "git push --delete origin HEAD",
            "git push --all origin",
            "git push --tags origin HEAD",
            "git push origin HEAD HEAD:refs/adlc/x",
            "git push origin HEAD:refs/adlc/cert/T-x",
            "git -C other push origin HEAD",
            "git push origin HEAD && touch src/a.rs",
            "git push origin HEAD > out.txt",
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
