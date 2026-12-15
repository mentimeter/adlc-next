//! The glob matcher. The token rules are vectors in
//! `conformance/vectors/path-rules/glob.jsonl`, which `vectors.rs` replays.

use adlc_paths::glob::any_match;

#[test]
fn any_match_is_true_when_one_pattern_matches() {
    let none: Vec<String> = Vec::new();
    assert!(!any_match(&none, "src/a.rs"));
    let patterns = vec!["docs/**".to_string(), "src/**".to_string()];
    assert!(any_match(&patterns, "src/a.rs"));
    assert!(any_match(&patterns, "docs/a.md"));
    assert!(!any_match(&patterns, "tests/a.rs"));
}
