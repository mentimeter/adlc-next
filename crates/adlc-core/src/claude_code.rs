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
//! - `transcript`: the session model, read from the session's own transcript.

pub mod activity;
mod doctor;
mod hook;
mod session;
mod tools;
pub mod transcript;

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
/// The Claude Code permission modes in which `AskUserQuestion` waits for a person.
/// In any other mode, a missing or unknown one included, the prompt can return
/// without a person, so the core records nothing from it (contract §8, "Owner
/// questions under Claude Code"). `auto` is not one of them: a session in it can
/// run with nobody there, and the prompt then returns a pick at once.
pub const ATTENDED_MODES: &[&str] = &["default", "acceptEdits", "plan"];

/// Whether the hook input's permission mode shows that a person answers the prompt.
pub fn attended(input: &serde_json::Value) -> bool {
    input["permission_mode"]
        .as_str()
        .is_some_and(|mode| ATTENDED_MODES.contains(&mode))
}

#[cfg(test)]
mod tests;
