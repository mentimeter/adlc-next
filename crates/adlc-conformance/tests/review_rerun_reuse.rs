//! Contract: build after review reuses the last quick test rerun only on the same
//! tree, config and full command, and its statement names the reused rerun.

use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_describes_build_reuse_of_the_quick_rerun() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("#### Build reuse of the quick test rerun")
        .expect("contract must have the build reuse section");
    let section = &contract[start..];
    let section = &section[..section[4..]
        .find("\n#")
        .map_or(section.len(), |end| end + 4)];
    for text in [
        "ran only the full `test.command`, not a scope, and it passed",
        "did not change the tree while it ran",
        "The final `HEAD` tree is the tree the rerun ran on",
        "`.adlc/config.json` and `ADLC_NEXT_CARGO_TEST_WRAPPER` are the same",
        "Otherwise build runs `test.command` as usual",
        "a later scoped or failed\nrerun leaves nothing to reuse",
        "Build still runs every done-when check",
        "the same evidence as a fresh build after review",
        "`reused-review-rerun`",
    ] {
        assert!(section.contains(text), "section must describe {text}");
    }
    for field in [
        "| `schema` | `adlc.review-rerun/1` |",
        "| `reusedRerun` |",
        "| `tree` |",
        "| `command` |",
        "| `full` | `true` |",
        "| `exit` | `0` |",
        "| `configDigest` |",
    ] {
        assert!(section.contains(field), "section must list {field}");
    }
    assert!(
        contract.contains("See \"Build reuse of the quick test rerun\"."),
        "Review: fixes must point to the reuse rule"
    );
}
