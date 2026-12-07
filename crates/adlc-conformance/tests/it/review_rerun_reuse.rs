//! Contract: build after review runs the full test command itself. It reuses no
//! result of a quick test rerun, because the run can write the run folder.

use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_says_build_never_reuses_the_quick_rerun() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("#### Build after the quick test rerun")
        .expect("contract must have the build after rerun section");
    let section = &contract[start..];
    let section = &section[..section[4..]
        .find("\n#")
        .map_or(section.len(), |end| end + 4)];
    for text in [
        "Build after review always runs `test.command` itself",
        "It does not reuse the result of a quick test rerun",
        "The quick test rerun leaves no record for build. Build reads none.",
        "a file there cannot prove\n  that a test command ran and passed",
        "A file in the run folder that claims an earlier pass changes nothing",
        "Build still runs every done-when check",
        "`build_runs_the_full_command_again_after_a_full_review_rerun`",
        "`a_review_rerun_keeps_no_record_for_build`",
    ] {
        assert!(section.contains(text), "section must describe {text}");
    }
    assert!(
        contract.contains("See\n\"Build after the quick test rerun\"."),
        "Review: fixes must point to the rule"
    );
    for gone in [
        "Build reuse of the quick test rerun",
        "reused-review-rerun",
        "adlc.review-rerun/1",
    ] {
        assert!(
            !contract.contains(gone),
            "contract must not describe {gone}"
        );
    }
}
