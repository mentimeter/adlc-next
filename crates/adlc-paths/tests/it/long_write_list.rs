//! A refusal for a step with a long `mayWrite` names the refused path and the closest entry,
//! and points to the step packet instead of repeating the list.
#![cfg(unix)]

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, LISTED_WRITES, StepContext, TEST_FIRST_DATA_NEXT, decide};
use serde_json::json;

fn repo() -> Scratch {
    let scratch = adlc_conformance::target_scratch!("long-write-list");
    std::fs::create_dir_all(scratch.path.join("repo/crates/one/src")).unwrap();
    scratch
}

/// A `test-first` step that may write 200 files with inline test modules, as in a large
/// Rust workspace.
fn context(scratch: &Scratch) -> StepContext {
    let mut may_write: Vec<String> = vec!["**/tests.rs".into(), "tests/**/*.rs".into()];
    for crate_no in 0..20 {
        for file in 0..10 {
            may_write.push(format!("crates/c{crate_no:02}/src/m{file:02}.rs"));
        }
    }
    StepContext {
        harness: "opencode".into(),
        root: scratch.path.join("repo").to_str().unwrap().into(),
        step: "test-first".into(),
        may_write,
        protected: vec![],
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn denied(decision: Decision) -> (String, String) {
    match decision {
        Decision::Deny { reason, next } => (reason, next),
        Decision::Allow | Decision::AllowWithWarning { .. } => panic!("expected a denial"),
    }
}

#[test]
fn a_refusal_names_the_closest_entry_and_not_the_whole_long_list() {
    let scratch = repo();
    let ctx = context(&scratch);
    let (reason, next) = denied(decide(
        &ctx,
        "write",
        &json!({"filePath": "crates/c07/src/new_module.rs", "content": "x"}),
    ));
    assert!(
        reason.contains("`crates/c07/src/new_module.rs`"),
        "{reason}"
    );
    // A plain-file entry shows as itself, not as its folder: only that file may be
    // written, not every file beside it.
    assert!(
        reason.contains("such as `crates/c07/src/m00.rs`;"),
        "{reason}"
    );
    assert!(!reason.contains("files in"), "{reason}");
    assert!(reason.contains("step packet's write lists"), "{reason}");
    assert!(!reason.contains("crates/c08"), "{reason}");
    assert!(!next.contains("crates/c08"), "{next}");
    // The refusal stays short, whatever the length of the list. The fixed test-first
    // notes in the next action do not depend on the list.
    let fixed = TEST_FIRST_DATA_NEXT.len();
    assert!(reason.len() < 200, "{} bytes: {reason}", reason.len());
    assert!(
        next.len() < fixed + 200,
        "{} bytes: {next}",
        next.len() - fixed
    );
}

#[test]
fn a_refusal_far_from_every_file_names_a_glob() {
    let scratch = repo();
    let ctx = context(&scratch);
    let (reason, _) = denied(decide(
        &ctx,
        "write",
        &json!({"filePath": "docs/notes.md", "content": "x"}),
    ));
    assert!(reason.contains("such as `**/tests.rs`"), "{reason}");
    assert!(reason.len() < 300, "{} bytes: {reason}", reason.len());
}

#[test]
fn a_short_list_is_still_given_in_full() {
    let scratch = repo();
    let mut ctx = context(&scratch);
    ctx.may_write.truncate(LISTED_WRITES);
    let (reason, next) = denied(decide(
        &ctx,
        "write",
        &json!({"filePath": "docs/notes.md", "content": "x"}),
    ));
    let all = ctx.may_write.join(", ");
    assert!(reason.contains(&all), "{reason}");
    assert!(next.contains(&all), "{next}");
}
