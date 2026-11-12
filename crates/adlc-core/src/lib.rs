//! The core of `adlc-next`. It holds all logic; harness adapters only forward.
//!
//! This crate is a placeholder so that CI has real code to format, lint and test.

/// Returns the version of this crate, as set in its `Cargo.toml`.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matches_the_manifest() {
        assert_eq!(version(), "0.0.0");
    }
}
