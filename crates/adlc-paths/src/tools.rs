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
    "subagent",
    "skill",
    "question",
];

/// A harness page renderer, independent of its namespace prefix.
pub fn is_render_tool(tool: &str) -> bool {
    tool.to_ascii_lowercase().ends_with("openchamber_render")
}

/// Tools with an explicit mapping, including the adapter's own entry point.
pub fn known_tool(tool: &str) -> bool {
    let name = tool.to_ascii_lowercase();
    is_render_tool(tool)
        || READ_TOOLS.contains(&name.as_str())
        || name.starts_with("lsp")
        || matches!(
            name.as_str(),
            "write"
                | "edit"
                | "multiedit"
                | "apply_patch"
                | "patch"
                | "bash"
                | "shell"
                | "adlc_next"
        )
}

/// The adapter does not enumerate LSP tools. Keep their read classification,
/// but do not let an arbitrary LSP-prefixed tool bypass command checks.
pub(crate) fn check_command_arguments(tool: &str) -> bool {
    !known_tool(tool) || tool.to_ascii_lowercase().starts_with("lsp") || is_render_tool(tool)
}

fn command_key(key: &str) -> String {
    key.chars()
        .filter(|c| !matches!(c, '_' | '-'))
        .collect::<String>()
        .to_ascii_lowercase()
}

fn command_argument(key: &str) -> bool {
    [
        "command",
        "cmd",
        "commands",
        "commandline",
        "cmdline",
        "run",
        "bin",
        "binary",
        "exe",
        "script",
        "code",
        "program",
        "exec",
        "shell",
        "args",
        "argv",
        "arguments",
        "params",
        "parameters",
        "input",
        "stdin",
        "keys",
        "data",
        "text",
        "line",
        "lines",
    ]
    .contains(&key)
}

fn argv_key(key: &str) -> bool {
    ["args", "argv", "arguments", "params", "parameters"].contains(&key)
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn quoted_argv(value: &Value) -> Option<String> {
    let array = value.as_array()?;
    array
        .iter()
        .map(|value| value.as_str().map(shell_quote))
        .collect::<Option<Vec<_>>>()
        .map(|words| words.join(" "))
}

/// Read command-like arguments of an unmapped tool. Work is bounded even for
/// strings under unrelated keys; passing the budget fails closed.
pub fn command_texts(args: &Value) -> Result<Vec<String>, String> {
    fn walk(
        value: &Value,
        key: &str,
        depth: usize,
        strings: &mut usize,
        texts: &mut Vec<String>,
    ) -> Result<(), String> {
        if depth > 8 {
            return Err("arguments are nested more than 8 levels; send a shallower call".into());
        }
        match value {
            Value::String(text) => {
                *strings += 1;
                if *strings > 1024 {
                    return Err(
                        "arguments hold more than 1,024 string values; send a smaller call".into(),
                    );
                }
                if command_argument(key) {
                    texts.push(text.clone());
                }
            }
            Value::Array(array) => {
                for value in array {
                    // An argv array represents one command: a printed literal
                    // argument must not become a separate executable command.
                    let child_key = if argv_key(key) { "" } else { key };
                    walk(value, child_key, depth + 1, strings, texts)?;
                }
                if command_argument(key)
                    && let Some(joined) = quoted_argv(value)
                {
                    texts.push(joined);
                }
            }
            Value::Object(object) => {
                for (key, value) in object {
                    walk(value, &command_key(key), depth + 1, strings, texts)?;
                }
                for (_, program) in object.iter().filter(|(key, _)| {
                    [
                        "command",
                        "cmd",
                        "program",
                        "file",
                        "executable",
                        "cmdline",
                        "run",
                        "bin",
                        "binary",
                        "exe",
                    ]
                    .contains(&command_key(key).as_str())
                }) {
                    let Some(program) = program.as_str() else {
                        continue;
                    };
                    for (_, args) in object.iter().filter(|(key, _)| argv_key(&command_key(key))) {
                        if let Some(args) = quoted_argv(args) {
                            texts.push(format!("{} {args}", shell_quote(program)));
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut texts = Vec::new();
    walk(args, "", 0, &mut 0, &mut texts)?;
    Ok(texts)
}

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
    classify_for_step(harness, tool, args, None)
}

pub(crate) fn classify_for_step(
    harness: &str,
    tool: &str,
    args: &Value,
    pull_request: Option<shell::PullRequest>,
) -> Access {
    if harness != "opencode" {
        return Access::Unknown {
            why: format!("the harness `{harness}` is not supported"),
        };
    }
    let name = tool.to_ascii_lowercase();
    match name.as_str() {
        n if READ_TOOLS.contains(&n) || n.starts_with("lsp") || is_render_tool(n) => Access::Read,
        "write" | "edit" | "multiedit" => write_access(&name, args),
        "apply_patch" | "patch" => match text(args, "patchText") {
            Some(patch_text) => match patch::targets(patch_text) {
                Ok(paths) => Access::Write(paths.into_iter().map(Target::new).collect()),
                Err(why) => Access::Unreadable {
                    why: format!("the patch cannot be read: {why}"),
                },
            },
            None => unreadable(&name, "patchText"),
        },
        "bash" | "shell" => shell_access(&name, args, pull_request),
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

fn write_access(tool: &str, args: &Value) -> Access {
    match (args.get("filePath"), args.get("path")) {
        (Some(Value::String(path)), None) | (None, Some(Value::String(path))) => {
            Access::Write(vec![Target::new(path)])
        }
        (Some(Value::String(file_path)), Some(Value::String(path))) if file_path == path => {
            Access::Write(vec![Target::new(path)])
        }
        (None, None) => Access::Unreadable {
            why: format!("`{tool}` has no text under `filePath` or `path`"),
        },
        (Some(Value::String(_)), Some(Value::String(_))) => Access::Unreadable {
            why: format!(
                "`{tool}` names different text under `filePath` and `path`; name the file once, under `filePath` or `path`"
            ),
        },
        _ => Access::Unreadable {
            why: format!(
                "`{tool}` requires `filePath` and `path` to hold strings when present; send the path as a string"
            ),
        },
    }
}

fn shell_access(tool: &str, args: &Value, pull_request: Option<shell::PullRequest>) -> Access {
    let Some(command) = text(args, "command") else {
        return unreadable(tool, "command");
    };
    let workdir = match args.get("workdir") {
        None | Some(Value::Null) => None,
        Some(Value::String(dir)) => Some(dir.as_str()),
        Some(_) => return unreadable(tool, "workdir"),
    };
    match shell::targets_for_step(command, workdir, pull_request) {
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
