//! Contract: a run explains at most 10 surviving mutants, and the `tests` reviewer reads them.

use adlc_conformance::vectors;
use std::fs;

#[test]
fn the_code_caps_explained_survivors_and_the_reviewer_reads_them() {
    let root = vectors::repo_root();
    let mutation = fs::read_to_string(root.join("crates/adlc-packs/src/mutation.rs")).unwrap();
    assert!(mutation.contains("pub const MAX_EXPLAINED: usize = 10;"));
    let prompt = fs::read_to_string(root.join("crates/adlc-review/reviewers/tests.md")).unwrap();
    assert!(
        prompt.contains(
            "- Each entry in `mutationExplanations` is a mutant that the tests do not kill"
        )
    );
}
