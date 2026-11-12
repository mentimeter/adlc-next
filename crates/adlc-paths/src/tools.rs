//! Which files a tool call reads or writes.
//!
//! The core, not the adapter, knows which argument of which tool is a path
//! (contract section 8). The map covers the tools of OpenCode. A tool the map
//! does not know is checked by the names of its arguments.

use crate::{patch, shell};
use serde_json::Value;

/// A path a tool call writes, as the call wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub raw: String,
    /// The working directory the path is relative to, when it is not the root.
    pub cwd: Option<String>,
}

impl Target {
    fn new(raw: impl Into<String>) -> Target {
        Target {
            raw: raw.into(),
            cwd: None,
        }
    }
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

/// Tools that only read, or that write nowhere in the repository.
const READ_TOOLS: &[&str] = &[
    "read",
    "glob",
    "grep",
    "list",
    "webfetch",
    "websearch",
    "codesearch",
    "todoread",
    "todowrite",
    "task",
    "skill",
    "question",
];

/// Argument names that hold a path, for a tool the map does not know.
const PATH_KEYS: &[&str] = &[
    "filePath",
    "path",
    "file",
    "filename",
    "target",
    "destination",
    "dest",
    "output",
    "outputPath",
    "directory",
];

/// Classifies one tool call of `harness`.
pub fn classify(harness: &str, tool: &str, args: &Value) -> Access {
    if harness != "opencode" {
        return Access::Unknown {
            why: format!("the harness `{harness}` is not supported"),
        };
    }
    let name = tool.to_ascii_lowercase();
    match name.as_str() {
        n if READ_TOOLS.contains(&n) || n.starts_with("lsp") => Access::Read,
        "write" | "edit" | "multiedit" => match text(args, "filePath") {
            Some(path) => Access::Write(vec![Target::new(path)]),
            None => unreadable(&name, "filePath"),
        },
        "apply_patch" | "patch" => match text(args, "patchText") {
            Some(patch_text) => match patch::targets(patch_text) {
                Ok(paths) => Access::Write(paths.into_iter().map(Target::new).collect()),
                Err(why) => Access::Unreadable {
                    why: format!("the patch cannot be read: {why}"),
                },
            },
            None => unreadable(&name, "patchText"),
        },
        "bash" | "shell" => shell_access(&name, args),
        _ => guess_by_argument_names(args),
    }
}

/// The string under `key`, if the arguments hold one.
fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn unreadable(tool: &str, key: &str) -> Access {
    Access::Unreadable {
        why: format!("`{tool}` has no text under `{key}`"),
    }
}

fn shell_access(tool: &str, args: &Value) -> Access {
    let Some(command) = text(args, "command") else {
        return unreadable(tool, "command");
    };
    let workdir = match args.get("workdir") {
        None | Some(Value::Null) => None,
        Some(Value::String(dir)) => Some(dir.as_str()),
        Some(_) => return unreadable(tool, "workdir"),
    };
    match shell::targets(command, workdir) {
        shell::ShellTargets::Known(targets) => Access::Write(targets),
        shell::ShellTargets::Unknown { why } => Access::Unknown { why },
    }
}

/// A tool the map does not know: every string under a path-like key is a path
/// it may write. With no such key it is taken to write nothing.
fn guess_by_argument_names(args: &Value) -> Access {
    let targets: Vec<Target> = PATH_KEYS
        .iter()
        .filter_map(|key| text(args, key))
        .filter(|path| !path.is_empty())
        .map(Target::new)
        .collect();
    if targets.is_empty() {
        Access::Read
    } else {
        Access::Write(targets)
    }
}
