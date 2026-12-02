//! Which files a tool call reads or writes.
//!
//! The core, not the adapter, knows which argument of which tool is a path
//! (contract section 8). The map covers the tools of OpenCode. The Claude Code
//! adapter maps its tools to these names first. A tool the map does not know is
//! checked by the names of its arguments.

use crate::{patch, shell};
use serde_json::Value;
use std::path::Path;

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

/// The harnesses whose tool calls the guard reads. Claude Code calls reach the guard
/// in the OpenCode names, as the Claude Code adapter maps them; unmapped tools keep
/// their own names.
pub const HARNESSES: &[&str] = &["opencode", "claude-code"];

/// Whether the guard reads the tool calls of `harness`.
pub fn supported_harness(harness: &str) -> bool {
    HARNESSES.contains(&harness)
}

/// Message-only tools, by harness (contract section 8, "Message tools"). Each sends text to
/// a person or to another session and writes no file. A name must match exactly, in the
/// same letter case, under its own harness. Every string of its arguments passes the
/// signing scan. A session that the tool reaches is outside this run's session tree.
pub const MESSAGE_TOOLS: &[(&str, &str)] =
    &[("claude-code", "mcp__claude-code-remote__send_message")];

/// Whether `tool` is a message-only tool of `harness`.
pub fn is_message_tool(harness: &str, tool: &str) -> bool {
    MESSAGE_TOOLS
        .iter()
        .any(|(name, message)| *name == harness && *message == tool)
}

/// The message-only tools of `harness`.
pub fn message_tools(harness: &str) -> impl Iterator<Item = &'static str> + '_ {
    MESSAGE_TOOLS
        .iter()
        .filter(move |(name, _)| *name == harness)
        .map(|(_, tool)| *tool)
}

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

/// Argument names that hold a path, for a tool the map does not know. Names are
/// compared after `command_key`: in lower case, without `_` and `-`.
const PATH_KEYS: &[&str] = &[
    "path",
    "paths",
    "filepath",
    "filepaths",
    "file",
    "files",
    "filename",
    "filenames",
    "notebookpath",
    "target",
    "targets",
    "targetpath",
    "destination",
    "destinations",
    "destinationpath",
    "dest",
    "destpath",
    "to",
    "output",
    "outputs",
    "outputpath",
    "outputfile",
    "outfile",
    "directory",
    "dir",
    "folder",
    "newpath",
    "oldpath",
    "source",
    "sources",
    "sourcepath",
    "src",
    "from",
];

/// Argument names that hold file text, not a path, for a tool the map does not know.
const CONTENT_KEYS: &[&str] = &["content", "contents", "oldstring", "newstring"];

/// Classifies one tool call of `harness`.
pub fn classify(harness: &str, tool: &str, args: &Value) -> Access {
    classify_for_step(harness, tool, args, None, None)
}

pub(crate) fn classify_for_step(
    harness: &str,
    tool: &str,
    args: &Value,
    pull_request: Option<shell::PullRequest>,
    root: Option<&Path>,
) -> Access {
    if !supported_harness(harness) {
        return Access::Unknown {
            why: format!("the harness `{harness}` is not supported"),
        };
    }
    if is_message_tool(harness, tool) {
        // Its arguments are a message and an address, not paths.
        return Access::Read;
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
        _ => guess_by_argument_names(args, root),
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

/// A tool the map does not know (contract section 8). Its path-like values are
/// write targets: every string under a path key, at any depth, and any other
/// string that looks like a path. With no path-like value it writes nothing.
fn guess_by_argument_names(args: &Value, root: Option<&Path>) -> Access {
    fn walk(
        value: &Value,
        under_path_key: bool,
        root: Option<&Path>,
        depth: usize,
        strings: &mut usize,
        targets: &mut Vec<Target>,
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
                if !text.is_empty() && (under_path_key || path_like(text, root)) {
                    targets.push(Target::new(text.as_str()));
                }
            }
            Value::Array(values) => {
                for value in values {
                    walk(value, under_path_key, root, depth + 1, strings, targets)?;
                }
            }
            Value::Object(object) => {
                for (key, value) in object {
                    let key = command_key(key);
                    if CONTENT_KEYS.contains(&key.as_str()) {
                        continue;
                    }
                    let under = under_path_key || PATH_KEYS.contains(&key.as_str());
                    walk(value, under, root, depth + 1, strings, targets)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut targets = Vec::new();
    if let Err(why) = walk(args, false, root, 0, &mut 0, &mut targets) {
        return Access::Unreadable { why };
    }
    if targets.is_empty() {
        Access::Read
    } else {
        Access::Write(targets)
    }
}

/// Whether a string under a key that is not a path key still names a path: an
/// absolute or home path, a path that starts with `.` or `..`, or a path that
/// exists in the repository, or whose parent folder below the root exists.
fn path_like(text: &str, root: Option<&Path>) -> bool {
    if text.contains(['\n', '\r', '\0']) || text.contains("://") {
        return false;
    }
    let bytes = text.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    if drive
        || text.starts_with(['/', '\\', '~'])
        || text == "."
        || text == ".."
        || ["./", ".\\", "../", "..\\"]
            .iter()
            .any(|prefix| text.starts_with(prefix))
    {
        return true;
    }
    let Some(root) = root else {
        return false;
    };
    let path = root.join(text);
    path.symlink_metadata().is_ok()
        || (text.contains(['/', '\\'])
            && path
                .parent()
                .is_some_and(|parent| parent != root && parent.is_dir()))
}
