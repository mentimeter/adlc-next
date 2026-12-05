//! The Claude Code adapter in the core (contract 7.3 and 8). The adapter files only install
//! the hooks and the MCP server; the core holds the logic, in four parts:
//!
//! - `session`: what the shell environment says about the Claude Code session, and doctor's
//!   session and MCP lines.
//! - `tools`: how the guard reads Claude Code tool calls, the agent verbs in a shell
//!   command, and the `adlc_next` MCP tool.
//! - `hook`: `adlc-next hook <event>`. Claude Code runs each hook as a shell command with
//!   one JSON object on stdin. The core maps the event to its own requests and prints
//!   Claude Code's hook output.
//! - `doctor`: doctor's `claude-code-hooks` line.

mod doctor;
mod hook;
mod session;
mod tools;

pub use doctor::*;
pub use hook::*;
pub use session::*;
pub use tools::*;

/// The events of `adlc-next hook`, with the Claude Code event that each one handles.
pub const EVENTS: &[(&str, &str)] = &[
    ("session-start", "SessionStart"),
    ("pre-tool-use", "PreToolUse"),
    ("post-tool-use", "PostToolUse"),
    ("stop", "Stop"),
];

/// The only tool whose completed calls the `post-tool-use` hook reads. Its group
/// in the settings matches only this tool.
pub const POST_TOOL_MATCHER: &str = crate::native_question::TOOL;

/// The value of `ADLC_NEXT_HARNESS` that the `session-start` hook sets.
pub const HARNESS: &str = "claude-code";
/// Names the harness for the command line. The `session-start` hook writes it.
pub const HARNESS_ENV: &str = "ADLC_NEXT_HARNESS";
/// The Claude Code session id. The command line uses it when `--session` is absent.
pub const SESSION_ENV: &str = "ADLC_NEXT_SESSION";
/// The model of the Claude Code session, when Claude Code reports it.
pub const MODEL_ENV: &str = "ADLC_NEXT_HARNESS_MODEL";
/// The real top-level folder of the Git repository that the Claude Code session was started
/// for. The `session-start` hook writes it.
pub const PROJECT_ENV: &str = "ADLC_NEXT_PROJECT";
/// The agent verbs that change run state or drive the gate. Under Claude Code, the command
/// line runs them only in the repository that the session was started for.
pub const PROJECT_VERBS: &[&str] = &["start", "next", "done", "answer", "rebase"];
/// The built-in Claude Code subagent type.
pub const DEFAULT_AGENT: &str = "general-purpose";

#[cfg(test)]
mod tests;
