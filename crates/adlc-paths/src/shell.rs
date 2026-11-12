//! The files a shell command writes, for POSIX-like command lines.

use crate::tools::Target;

/// What a command line writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellTargets {
    /// The command writes exactly these paths.
    Known(Vec<Target>),
    /// The core cannot tell what the command writes.
    Unknown { why: String },
}

/// The write targets of `command`, run in `workdir` (the root when `None`).
pub fn targets(command: &str, workdir: Option<&str>) -> ShellTargets {
    todo!("issue #3")
}
