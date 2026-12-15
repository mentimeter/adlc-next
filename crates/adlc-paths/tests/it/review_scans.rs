//! Reviewed scan cases keep rule-specific reasons and next actions.
//! The cases without links on disk are vectors in
//! `conformance/vectors/path-rules/tool-before.jsonl` (`tool-before.review-scan-*`).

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
fn folder_transfer_denial_names_the_worktree_root() {
    let mut ctx = context();
    ctx.protected.clear();
    let Decision::Deny { reason, .. } = decide(&ctx, "bash", &json!({"command": "cp -r tpl/. ."}))
    else {
        panic!("allowed a folder copy into the root");
    };
    assert!(reason.contains("The repository root"), "{reason}");
    assert!(!reason.contains("``"), "{reason}");
}
