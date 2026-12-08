//! Which files a tool call reads or writes.
//!
//! The core, not the adapter, knows which argument of which tool is a path
//! (contract section 8). The map covers the tools of OpenCode. The Claude Code
//! adapter maps its tools to these names first. A tool the map does not know is
//! checked by the names of its arguments.

use crate::quote::shell_quote;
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

/// Read-only harness tools, by harness (contract section 8, "Harness read tools"). Each
/// only reads the harness's own state, such as its deferred tool list or its queued
/// notifications, and writes no file. A name must match exactly, in the same letter case,
/// under its own harness, and the arguments must have the listed shape.
pub const HARNESS_READ_TOOLS: &[(&str, &str)] = &[
    ("claude-code", "ToolSearch"),
    ("claude-code", "ReadNotifications"),
    ("claude-code", "Monitor"),
];

/// Whether `tool` is a read-only harness tool of `harness`, called with arguments of its
/// exact shape. Any other shape is read as an unmapped tool.
pub fn is_harness_read_tool(harness: &str, tool: &str, args: &Value) -> bool {
    if !HARNESS_READ_TOOLS
        .iter()
        .any(|(name, read)| *name == harness && *read == tool)
    {
        return false;
    }
    let Some(object) = args.as_object() else {
        return false;
    };
    match tool {
        // `query` names tools to load or words to search for. `max_results` bounds the list.
        "ToolSearch" => {
            object.get("query").is_some_and(Value::is_string)
                && object.iter().all(|(key, value)| match key.as_str() {
                    "query" => value.is_string(),
                    "max_results" => value.is_u64(),
                    _ => false,
                })
        }
        "ReadNotifications" => object.is_empty(),
        // The WebSocket form streams frames from `ws.url` and runs no command. The Claude
        // Code adapter reads the `command` form as `Bash`.
        "Monitor" => {
            object.get("ws").is_some_and(websocket_source)
                && object.iter().all(|(key, value)| match key.as_str() {
                    "ws" => true,
                    "description" => value.is_string(),
                    "timeout_ms" => value.is_number(),
                    _ => false,
                })
        }
        _ => false,
    }
}

/// A Monitor `ws` value: a URL and an optional list of subprotocol names.
fn websocket_source(ws: &Value) -> bool {
    ws.as_object().is_some_and(|ws| {
        ws.get("url").is_some_and(Value::is_string)
            && ws.iter().all(|(key, value)| match key.as_str() {
                "url" => true,
                "protocols" => value
                    .as_array()
                    .is_some_and(|names| names.iter().all(Value::is_string)),
                _ => false,
            })
    })
}

/// Harness tools that can run a command, start a process or write files in a form the
/// guard cannot read, by harness (contract section 8, "Tools that run what the guard cannot
/// read"). A name must match exactly, in the same letter case, under its own harness. The
/// guard reads such a call as a command it cannot read, so a step that restricts writes
/// denies it. The Claude Code adapter maps the forms it can read first: `Monitor` with only
/// a `command` becomes `bash`, and `Task` or `Agent` without `isolation` becomes `task`.
pub const OPAQUE_TOOLS: &[(&str, &str)] = &[
    ("claude-code", "Monitor"),
    ("claude-code", "PowerShell"),
    ("claude-code", "EnterWorktree"),
    ("claude-code", "ExitWorktree"),
    ("claude-code", "Task"),
    ("claude-code", "Agent"),
    ("claude-code", "Workflow"),
    ("claude-code", "REPL"),
];

/// Harness tools that keep only the harness's own state, by harness (contract section 8,
/// "Unlisted tools in narrow steps"). Each writes no file and runs no command. A name must
/// match exactly, in the same letter case, under its own harness. The guard still reads their
/// arguments as those of an unmapped tool. The list only exempts them from the denial of an
/// unlisted tool in a narrow step.
pub const HARNESS_STATE_TOOLS: &[(&str, &str)] = &[
    // The task list.
    ("claude-code", "TaskCreate"),
    ("claude-code", "TaskGet"),
    ("claude-code", "TaskList"),
    ("claude-code", "TaskUpdate"),
    ("claude-code", "TaskOutput"),
    ("claude-code", "TaskStop"),
    // Plan mode.
    ("claude-code", "EnterPlanMode"),
    ("claude-code", "ExitPlanMode"),
    // Tool search, agents and notifications, in any argument shape.
    ("claude-code", "ToolSearch"),
    ("claude-code", "ListAgents"),
    ("claude-code", "ReadNotifications"),
    ("claude-code", "PushNotification"),
    // MCP resources, read through the harness.
    ("claude-code", "ListMcpResourcesTool"),
    ("claude-code", "ReadMcpResourceTool"),
];

/// Whether `tool` is a harness-state tool of `harness`.
pub fn is_harness_state_tool(harness: &str, tool: &str) -> bool {
    HARNESS_STATE_TOOLS
        .iter()
        .any(|(name, state)| *name == harness && *state == tool)
}

/// Whether `tool` of `harness` is on none of the guard's lists: not mapped, not a message
/// tool, not a harness read or state tool, and not an opaque tool. A narrow step denies such a
/// tool even when its arguments name no path and no command (contract section 8, "Unlisted
/// tools in narrow steps").
pub fn unlisted_tool(harness: &str, tool: &str, args: &Value) -> bool {
    !known_tool(tool)
        && !is_message_tool(harness, tool)
        && !has_message_ids(harness, tool)
        && !is_harness_read_tool(harness, tool, args)
        && !is_harness_state_tool(harness, tool)
        && !is_opaque_tool(harness, tool)
}

/// Whether `tool` of `harness` can run or write in a form the guard cannot read.
pub fn is_opaque_tool(harness: &str, tool: &str) -> bool {
    OPAQUE_TOOLS
        .iter()
        .any(|(name, opaque)| *name == harness && *opaque == tool)
}

/// The read-only harness tools of `harness`.
pub fn harness_read_tools(harness: &str) -> impl Iterator<Item = &'static str> + '_ {
    HARNESS_READ_TOOLS
        .iter()
        .filter(move |(name, _)| *name == harness)
        .map(|(_, tool)| *tool)
}

/// Arguments that address a message, by harness and tool (contract section 8, "Message
/// tools"). Each holds the id of an agent or a session, not a path. The guard skips a
/// string directly under a listed key. Every other argument of the tool keeps the
/// reading of an unmapped tool.
pub const MESSAGE_ID_KEYS: &[(&str, &str, &str)] = &[("claude-code", "SendMessage", "to")];

/// Whether `harness` lists message ids for `tool`. Such a tool can carry text to an agent,
/// so every string of its arguments passes the signing scan.
pub fn has_message_ids(harness: &str, tool: &str) -> bool {
    MESSAGE_ID_KEYS
        .iter()
        .any(|(name, id_tool, _)| *name == harness && *id_tool == tool)
}

/// The arguments of `tool` without its message ids, when `harness` lists any for it.
fn without_message_ids(harness: &str, tool: &str, args: &Value) -> Option<Value> {
    let mut object = args.as_object()?.clone();
    let mut removed = false;
    for (_, _, key) in MESSAGE_ID_KEYS
        .iter()
        .filter(|(name, id_tool, _)| *name == harness && *id_tool == tool)
    {
        if object.get(*key).is_some_and(Value::is_string) {
            object.remove(*key);
            removed = true;
        }
    }
    removed.then_some(Value::Object(object))
}

/// The name of the OpenChamber page renderer.
pub const RENDER_TOOL: &str = "openchamber_render";

/// The harness's own language-server tools (contract section 8, "Language-server tools"). Each
/// only reads. A name must match one of these exactly, without regard to letter case. A tool
/// that only starts with `lsp`, such as one of an MCP server, is read as an unmapped tool.
pub const LSP_TOOLS: &[&str] = &["lsp", "lsp_hover", "lsp_diagnostics"];

/// Whether `tool` is a language-server tool of the harness.
pub fn is_lsp_tool(tool: &str) -> bool {
    LSP_TOOLS.iter().any(|lsp| lsp.eq_ignore_ascii_case(tool))
}

/// Whether `tool` is the OpenChamber page renderer: [`RENDER_TOOL`] alone, or after one MCP
/// namespace and `_`, without regard to letter case. A name that only ends in the renderer's
/// name, such as `xopenchamber_render`, is not the renderer.
pub fn is_render_tool(tool: &str) -> bool {
    let name = tool.to_ascii_lowercase();
    name == RENDER_TOOL
        || name.strip_suffix(RENDER_TOOL).is_some_and(|namespace| {
            namespace.len() > 1
                && namespace.ends_with('_')
                && namespace
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
}

/// Whether the signing scan reads every string of the arguments of `tool` as page text: the
/// renderer, and any tool whose name ends in the renderer's name. The second covers a look-alike
/// that the guard does not read as the renderer.
pub(crate) fn scans_as_page(tool: &str) -> bool {
    tool.to_ascii_lowercase().ends_with(RENDER_TOOL)
}

/// Tools with an explicit mapping, including the adapter's own entry point.
pub fn known_tool(tool: &str) -> bool {
    let name = tool.to_ascii_lowercase();
    is_render_tool(tool)
        || READ_TOOLS.contains(&name.as_str())
        || is_lsp_tool(tool)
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

/// Whether the command-argument checks read the arguments of `tool`: an unmapped tool, a
/// language-server tool and any tool that the signing scan reads as a page.
pub(crate) fn check_command_arguments(tool: &str) -> bool {
    !known_tool(tool) || is_lsp_tool(tool) || scans_as_page(tool)
}

fn command_key(key: &str) -> String {
    key.chars()
        .filter(|c| !matches!(c, '_' | '-'))
        .collect::<String>()
        .to_ascii_lowercase()
}

fn command_argument(key: &str) -> bool {
    COMMAND_KEYS.contains(&key) || SIGNING_TEXT_KEYS.contains(&key)
}

fn argv_key(key: &str) -> bool {
    ARGV_KEYS.contains(&key)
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
                for (_, program) in object
                    .iter()
                    .filter(|(key, _)| PROGRAM_KEYS.contains(&command_key(key).as_str()))
                {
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

/// Argument names that hold a command, code, or input to a running program, for a tool the map
/// does not know (contract section 8, "Command keys"). Names are compared after `command_key`:
/// in lower case, without `_` and `-`. The signing scan reads the strings under them, a
/// nonempty string under one at any depth makes the call one whose writes the guard cannot
/// read, and a broad step scans them as commands. Input keys are here because a tool that
/// feeds text to a terminal or a process can run a command in it.
pub const COMMAND_KEYS: &[&str] = &[
    // Commands and code.
    "command",
    "commands",
    "cmd",
    "cmds",
    "cmdline",
    "commandline",
    "script",
    "scripts",
    "code",
    "program",
    "exec",
    "executable",
    "shell",
    "bash",
    "sh",
    "powershell",
    "pwsh",
    "run",
    "bin",
    "binary",
    "exe",
    // Argument lists.
    "args",
    "argv",
    "arguments",
    "params",
    "parameters",
    // Input to a terminal or a running process.
    "input",
    "stdin",
    "keys",
    "data",
    "line",
    "lines",
];

/// Keys that the signing scan reads besides [`COMMAND_KEYS`]. Text under them can carry
/// signing words to a person or a terminal, but a tool that saves a file also names its
/// content so, so the key alone does not make a call one whose writes the guard cannot read.
const SIGNING_TEXT_KEYS: &[&str] = &["text"];

/// Command keys whose array is one argv: its strings are one command's words, not separate
/// commands.
const ARGV_KEYS: &[&str] = &["args", "argv", "arguments", "params", "parameters"];

/// Keys that name a program, which the signing scan joins with an argv in the same object.
const PROGRAM_KEYS: &[&str] = &[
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
];

/// Argument names that hold file text, not a path, for a tool the map does not know.
const CONTENT_KEYS: &[&str] = &["content", "contents", "oldstring", "newstring"];

/// Classifies one tool call of `harness`.
pub fn classify(harness: &str, tool: &str, args: &Value) -> Access {
    classify_for_step(harness, tool, args, None, None)
}

/// Classifies one tool call of `harness`, with relative paths read against the repository at
/// `root`.
pub fn classify_at(harness: &str, tool: &str, args: &Value, root: &Path) -> Access {
    classify_for_step(harness, tool, args, None, Some(root))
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
    if is_message_tool(harness, tool) || is_harness_read_tool(harness, tool, args) {
        // Its arguments are a message and an address, or a query of the harness, not paths.
        return Access::Read;
    }
    if is_opaque_tool(harness, tool) {
        return Access::Unknown {
            why: format!(
                "`{tool}` can run a command or write files in a form the guard cannot read"
            ),
        };
    }
    if let Some(args) = without_message_ids(harness, tool, args) {
        return guess_by_argument_names(&args, root);
    }
    let name = tool.to_ascii_lowercase();
    match name.as_str() {
        n if READ_TOOLS.contains(&n) || is_lsp_tool(n) || is_render_tool(n) => Access::Read,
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
        // The adapter's own entry point. Its arguments go to the core, which checks each
        // action itself; they are never a command or a write target.
        "adlc_next" => Access::Read,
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

/// A tool the map does not know (contract section 8). A nonempty string under a
/// command key makes the call one whose writes the guard cannot read. Otherwise its
/// path-like values are write targets: every string under a path key, at any depth,
/// and any other string that looks like a path. With no path-like value it writes
/// nothing.
fn guess_by_argument_names(args: &Value, root: Option<&Path>) -> Access {
    let found = match guess(args, root) {
        Ok(found) => found,
        Err(why) => return Access::Unreadable { why },
    };
    if let Some(key) = found.command_key {
        return Access::Unknown {
            why: format!(
                "the tool may run the command under `{key}`, and the guard cannot read what an unmapped tool runs"
            ),
        };
    }
    if found.targets.is_empty() {
        Access::Read
    } else {
        Access::Write(found.targets)
    }
}

/// The path-like values of a tool call, read as for a tool the map does not know. A call
/// that the guard reads as a command it cannot read still writes these paths, so a step
/// checks them before the rule for unknown commands.
pub(crate) fn guessed_targets(args: &Value, root: Option<&Path>) -> Vec<Target> {
    guess(args, root)
        .map(|found| found.targets)
        .unwrap_or_default()
}

struct Found {
    targets: Vec<Target>,
    command_key: Option<String>,
}

fn guess(args: &Value, root: Option<&Path>) -> Result<Found, String> {
    fn walk(
        value: &Value,
        under_path_key: bool,
        under_exec_key: Option<&str>,
        root: Option<&Path>,
        depth: usize,
        strings: &mut usize,
        found: &mut Found,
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
                if let Some(key) = under_exec_key
                    && !text.trim().is_empty()
                    && found.command_key.is_none()
                {
                    found.command_key = Some(key.to_string());
                }
                // A `file:` URI names a path under any key.
                if let Some(path) = file_uri_path(text)? {
                    found.targets.push(Target::new(path));
                } else if !text.is_empty() && (under_path_key || path_like(text, root)) {
                    found.targets.push(Target::new(text.as_str()));
                }
            }
            Value::Array(values) => {
                for value in values {
                    walk(
                        value,
                        under_path_key,
                        under_exec_key,
                        root,
                        depth + 1,
                        strings,
                        found,
                    )?;
                }
            }
            Value::Object(object) => {
                for (name, value) in object {
                    // A key inside a command value can hold the command too.
                    if let Some(key) = under_exec_key
                        && !name.trim().is_empty()
                        && found.command_key.is_none()
                    {
                        found.command_key = Some(key.to_string());
                    }
                    let key = command_key(name);
                    let exec = if COMMAND_KEYS.contains(&key.as_str()) {
                        Some(name.as_str())
                    } else {
                        under_exec_key
                    };
                    if CONTENT_KEYS.contains(&key.as_str()) {
                        // File text is not a path, but a command key nested under a
                        // content key still runs.
                        if !value.is_string() {
                            let mut inner = Found {
                                targets: Vec::new(),
                                command_key: None,
                            };
                            walk(value, false, exec, None, depth + 1, strings, &mut inner)?;
                            if found.command_key.is_none() {
                                found.command_key = inner.command_key;
                            }
                        }
                        continue;
                    }
                    let under = under_path_key || PATH_KEYS.contains(&key.as_str());
                    walk(value, under, exec, root, depth + 1, strings, found)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut found = Found {
        targets: Vec::new(),
        command_key: None,
    };
    walk(args, false, None, root, 0, &mut 0, &mut found)?;
    Ok(found)
}

/// The command texts of a call that a broad step scans (contract section 8, "Broad steps:
/// tools the guard cannot read"). Each value under a command key gives one text: its
/// strings, at any depth, joined by spaces. Command keys count at any depth, also under a
/// content key. A call nested more than 8 levels deep, or with more than 1,024 strings, is
/// an error, so the step denies it.
pub(crate) fn exec_texts(args: &Value) -> Result<Vec<String>, String> {
    fn too_deep() -> String {
        "arguments are nested more than 8 levels; send a shallower call".into()
    }
    fn too_many() -> String {
        "arguments hold more than 1,024 string values; send a smaller call".into()
    }
    fn strings<'a>(
        value: &'a Value,
        depth: usize,
        count: &mut usize,
        out: &mut Vec<&'a str>,
    ) -> Result<(), String> {
        if depth > 8 {
            return Err(too_deep());
        }
        match value {
            Value::String(text) => {
                *count += 1;
                if *count > 1024 {
                    return Err(too_many());
                }
                out.push(text);
            }
            Value::Array(values) => {
                for value in values {
                    strings(value, depth + 1, count, out)?;
                }
            }
            Value::Object(object) => {
                // A tool can read its command from a key, so keys count as text too.
                for (key, value) in object {
                    *count += 1;
                    if *count > 1024 {
                        return Err(too_many());
                    }
                    out.push(key);
                    strings(value, depth + 1, count, out)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn walk(
        value: &Value,
        depth: usize,
        count: &mut usize,
        texts: &mut Vec<String>,
    ) -> Result<(), String> {
        if depth > 8 {
            return Err(too_deep());
        }
        match value {
            Value::Array(values) => {
                for value in values {
                    walk(value, depth + 1, count, texts)?;
                }
            }
            Value::Object(object) => {
                for (name, value) in object {
                    if COMMAND_KEYS.contains(&command_key(name).as_str()) {
                        let mut parts = Vec::new();
                        strings(value, depth + 1, count, &mut parts)?;
                        let text = parts.join(" ");
                        if !text.trim().is_empty() {
                            texts.push(text);
                        }
                    } else {
                        walk(value, depth + 1, count, texts)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut texts = Vec::new();
    walk(args, 0, &mut 0, &mut texts)?;
    Ok(texts)
}

/// Argument names that set the working folder of a command, compared after `command_key`.
const WORKDIR_KEYS: &[&str] = &[
    "workdir",
    "cwd",
    "workingdir",
    "workingdirectory",
    "currentdir",
    "currentdirectory",
    "chdir",
    "dir",
];

/// The string values under a working-folder key of a call, at any depth. A broad step
/// scans a tool's command from each of them. The depth and string limits of
/// `exec_texts` apply.
pub(crate) fn workdir_values(args: &Value) -> Vec<&str> {
    fn walk<'a>(value: &'a Value, depth: usize, out: &mut Vec<&'a str>) {
        if depth > 8 {
            return;
        }
        match value {
            Value::Array(values) => values.iter().for_each(|value| walk(value, depth + 1, out)),
            Value::Object(object) => {
                for (name, value) in object {
                    if WORKDIR_KEYS.contains(&command_key(name).as_str())
                        && let Some(dir) = value.as_str()
                        && !out.contains(&dir)
                    {
                        out.push(dir);
                    }
                    walk(value, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(args, 0, &mut out);
    out
}

/// The path that a `file:` URI names, for a tool the map does not know. The scheme is matched
/// without regard to letter case. The host must be empty or `localhost`, and `%XX` escapes are
/// decoded. `None` when the text is not a `file:` URI. An error when it is one that the guard
/// cannot read, so the call is denied.
pub(crate) fn file_uri_path(text: &str) -> Result<Option<String>, String> {
    let trimmed = text.trim_start();
    if trimmed.len() < 5 || !trimmed[..5].eq_ignore_ascii_case("file:") {
        return Ok(None);
    }
    let unreadable = || {
        format!(
            "cannot read the file URI `{}`; name the file by its path",
            text.chars().take(200).collect::<String>()
        )
    };
    let rest = &trimmed[5..];
    let path = match rest.strip_prefix("//") {
        Some(authority_and_path) => {
            let (host, path) = match authority_and_path.find('/') {
                Some(slash) => authority_and_path.split_at(slash),
                None => (authority_and_path, ""),
            };
            if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) || path.is_empty() {
                return Err(unreadable());
            }
            path
        }
        None => rest,
    };
    // A query or a fragment is not part of the path.
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let mut bytes = Vec::with_capacity(path.len());
    let mut chars = path.bytes();
    while let Some(byte) = chars.next() {
        if byte == b'%' {
            let high = chars.next().and_then(|c| (c as char).to_digit(16));
            let low = chars.next().and_then(|c| (c as char).to_digit(16));
            match (high, low) {
                (Some(high), Some(low)) => bytes.push((high * 16 + low) as u8),
                _ => return Err(unreadable()),
            }
        } else {
            bytes.push(byte);
        }
    }
    let mut path = String::from_utf8(bytes).map_err(|_| unreadable())?;
    if path.is_empty() || path.contains('\0') {
        return Err(unreadable());
    }
    // `file:///C:/x` names the Windows path `C:/x`.
    let drive = path.as_bytes();
    if drive.len() >= 3 && drive[0] == b'/' && drive[1].is_ascii_alphabetic() && drive[2] == b':' {
        path.remove(0);
    }
    Ok(Some(path))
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
