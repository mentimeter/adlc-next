//! The glob matcher of `mayWrite`, frozen and harness-owned patterns.

/// True when `path` matches `pattern` in full.
pub fn matches(pattern: &str, path: &str) -> bool {
    todo!("issue #3")
}

/// True when `path` matches at least one of `patterns`.
pub fn any_match(patterns: &[String], path: &str) -> bool {
    todo!("issue #3")
}
