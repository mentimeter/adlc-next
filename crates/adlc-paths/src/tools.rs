//! Which files a tool call reads or writes.

/// A path a tool call writes, as the call wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub raw: String,
    /// The working directory the path is relative to, when it is not the root.
    pub cwd: Option<String>,
}

/// What a tool call does to files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// Nothing is written.
    Read,
    /// These paths are written.
    Write(Vec<Target>),
    /// The call may write, and the core cannot tell what.
    Unknown { why: String },
    /// The call is malformed, so the core cannot read it. Always denied.
    Unreadable { why: String },
}

/// Classifies one tool call of `harness`.
pub fn classify(harness: &str, tool: &str, args: &serde_json::Value) -> Access {
    todo!("issue #3")
}
