//! The token rules of the glob matcher, and the cases of issue #3.

use adlc_paths::glob::{any_match, matches};

#[test]
fn literals_match_in_full_and_by_case() {
    assert!(matches("src/lib.rs", "src/lib.rs"));
    assert!(!matches("src/lib.rs", "src/lib.rsx"));
    assert!(!matches("src/lib.rs", "xsrc/lib.rs"));
    assert!(!matches("src/lib.rs", "SRC/lib.rs"));
    assert!(matches("a.b+c(d)", "a.b+c(d)"));
    assert!(!matches("a.b", "axb"));
}

#[test]
fn empty_pattern_matches_only_the_empty_path() {
    assert!(matches("", ""));
    assert!(!matches("", "a"));
}

#[test]
fn star_stops_at_a_slash_and_may_be_empty() {
    assert!(matches("src/*", "src/lib.rs"));
    assert!(matches("src/*", "src/"));
    assert!(!matches("src/*", "src/a/b.rs"));
    assert!(matches("*", ""));
    assert!(!matches("*", "a/b"));
    assert!(matches("*.md", "README.md"));
    assert!(!matches("*.md", "docs/a.md"));
    assert!(matches("a/*/c", "a/b/c"));
    assert!(matches("a/*/c", "a//c"));
    assert!(!matches("a/*/c", "a/b/d/c"));
    assert!(matches("src/*.rs", "src/.hidden.rs"));
}

#[test]
fn double_star_crosses_slashes() {
    assert!(matches("src/**", "src/a/b/c.rs"));
    assert!(matches("src/**", "src/"));
    assert!(!matches("src/**", "src"));
    assert!(matches("**", ""));
    assert!(matches("**", "any/depth/at/all.txt"));
    assert!(matches("a/**b", "a/x/yb"));
    assert!(matches("**.rs", "a/b.rs"));
}

#[test]
fn double_star_slash_is_nothing_or_a_run_ending_in_a_slash() {
    assert!(matches("**/frozen.md", "frozen.md"));
    assert!(matches("**/frozen.md", "x/frozen.md"));
    assert!(matches("**/frozen.md", "x/y/frozen.md"));
    assert!(!matches("**/frozen.md", "xfrozen.md"));
    assert!(matches("src/**/mod.rs", "src/mod.rs"));
    assert!(matches("src/**/mod.rs", "src/a/b/mod.rs"));
    assert!(!matches("src/**/mod.rs", "src/amod.rs"));
    assert!(matches("src/**/*", "src/a"));
    assert!(!matches("src/**/*", "src"));
    assert!(matches("**/", ""));
    assert!(matches("**/", "a/"));
    assert!(!matches("**/", "a"));
    assert!(matches("**/*.test.ts", "a.test.ts"));
    assert!(matches("**/*.test.ts", "src/deep/x.test.ts"));
    assert!(!matches("**/*.test.ts", "src/x.test.tsx"));
}

#[test]
fn three_stars_are_a_double_star_then_a_star() {
    assert!(matches("a/***", "a/x/y"));
    assert!(matches("a/***b", "a/x/yb"));
}

#[test]
fn question_mark_and_bracket_are_literals() {
    assert!(!matches("a?c", "abc"));
    assert!(matches("a?c", "a?c"));
    assert!(!matches("[ab]", "a"));
    assert!(matches("[ab]", "[ab]"));
}

#[test]
fn the_matcher_compares_text_and_does_not_normalise() {
    assert!(!matches("./src/**", "src/a.rs"));
    assert!(!matches("src/**", "./src/a.rs"));
}

#[test]
fn bytes_are_bytes() {
    assert!(matches("docs/*", "docs/ünï.md"));
    assert!(matches("docs/ü*", "docs/ünï.md"));
    // A newline is an ordinary byte: both stars cross it.
    assert!(matches("src/**/frozen.md", "src/a\nb/frozen.md"));
    assert!(matches("src/*", "src/a\nb"));
}

#[test]
fn any_match_is_true_when_one_pattern_matches() {
    let none: Vec<String> = Vec::new();
    assert!(!any_match(&none, "src/a.rs"));
    let patterns = vec!["docs/**".to_string(), "src/**".to_string()];
    assert!(any_match(&patterns, "src/a.rs"));
    assert!(any_match(&patterns, "docs/a.md"));
    assert!(!any_match(&patterns, "tests/a.rs"));
}

#[test]
fn issue_cases_at_matcher_level() {
    // mayWrite of the plan and build steps.
    assert!(matches(".adlc/changes/T-X/**", ".adlc/changes/T-X/spec.md"));
    assert!(!matches(".adlc/changes/T-X/**", "src/lib.rs"));
    assert!(matches(
        ".adlc/changes/*/spec.md",
        ".adlc/changes/T-1/spec.md"
    ));
    assert!(!matches(
        ".adlc/changes/*/spec.md",
        ".adlc/changes/T-1/old/spec.md"
    ));
    // A frozen file and a harness-owned folder.
    assert!(matches("tests/fee_test.rs", "tests/fee_test.rs"));
    assert!(matches(".harness/scratch/**", ".harness/scratch/out.json"));
}
