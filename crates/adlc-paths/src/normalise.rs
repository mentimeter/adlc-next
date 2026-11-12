//! Turns the path of a tool call into a path relative to the repository root.

use std::fmt;

/// Why a path cannot be made relative to the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    /// The path leads outside the repository.
    OutsideRoot { raw: String },
    /// The path starts with `~`, which the core does not expand.
    Home { raw: String },
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("issue #3")
    }
}

impl std::error::Error for PathError {}

/// The path `raw`, as seen from the working directory `cwd` (the root when
/// `None`), as a path relative to `root` with `/` separators and no `.` or
/// `..` parts. The root itself is the empty string.
pub fn normalise(root: &str, cwd: Option<&str>, raw: &str) -> Result<String, PathError> {
    todo!("issue #3")
}
