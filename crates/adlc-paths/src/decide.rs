//! The `tool-before` decision (contract section 8).
//!
//! Reads are always allowed. A write is checked path by path, in this order:
//!
//! 1. outside the repository: deny;
//! 2. frozen: deny, even when the step may write it;
//! 3. harness-owned: allow, in every step;
//! 4. inside the step's `mayWrite`: allow;
//! 5. anything else: deny.
//!
//! One denied path denies the whole call. A denial always says why and what
//! to do next (contract 7.2).

use crate::glob;
use crate::normalise::PathError;
use crate::resolve::{ResolveError, resolve};
use crate::tools::{Access, Target, classify};
use serde_json::{Value, json};

/// The deepest chain of parent sessions that [`decide_for_session`] follows.
const MAX_SESSION_DEPTH: usize = 32;

/// What the core knows about the open step of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepContext {
    pub harness: String,
    pub root: String,
    pub step: String,
    pub may_write: Vec<String>,
    pub frozen: Vec<String>,
    pub harness_owned: Vec<String>,
}

/// The answer to a tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny { reason: String, next: String },
}

impl Decision {
    /// `{"decision":"allow"}` or `{"decision":"deny","reason":…,"next":…}`.
    pub fn to_json(&self) -> Value {
        match self {
            Decision::Allow => json!({"decision": "allow"}),
            Decision::Deny { reason, next } => {
                json!({"decision": "deny", "reason": reason, "next": next})
            }
        }
    }
}

fn deny(reason: String, next: String) -> Decision {
    Decision::Deny { reason, next }
}

/// True when no `mayWrite` pattern matches every path.
pub fn is_narrow(may_write: &[String]) -> bool {
    !may_write.iter().any(|p| glob::matches_every_path(p))
}

/// Decides one tool call against the open step.
pub fn decide(ctx: &StepContext, tool: &str, args: &Value) -> Decision {
    if ctx.harness != "opencode" {
        return deny(
            format!("The harness `{}` is not supported.", ctx.harness),
            "Run this change in opencode; only opencode is supported.".into(),
        );
    }
    match classify(&ctx.harness, tool, args) {
        Access::Read => Decision::Allow,
        Access::Unreadable { why } => deny(
            format!("Cannot read this `{tool}` call: {why}."),
            "Send the call again in the form the tool expects, or use write, edit or apply_patch."
                .into(),
        ),
        Access::Unknown { why } => decide_unknown(ctx, tool, &why),
        Access::Write(targets) => {
            for target in &targets {
                if let Some(denial) = check_target(ctx, target) {
                    return denial;
                }
            }
            Decision::Allow
        }
    }
}

/// A call that may write, with no way to tell where: allowed only when the
/// step could not be harmed by it.
fn decide_unknown(ctx: &StepContext, tool: &str, why: &str) -> Decision {
    let narrow = is_narrow(&ctx.may_write);
    if !narrow && ctx.frozen.is_empty() {
        return Decision::Allow;
    }
    let what = if matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell") {
        "shell command"
    } else {
        "tool call"
    };
    let limit = if narrow {
        format!("may write only {}", list_or_none(&ctx.may_write))
    } else {
        "has frozen files".to_string()
    };
    deny(
        format!(
            "Cannot find what this {what} writes ({why}), and step `{}` {limit}.",
            ctx.step
        ),
        "Use write, edit or apply_patch, or a plain command that names its targets, such as `cmd > file`."
            .into(),
    )
}

/// `a, b`, or `nothing` for an empty list.
fn list_or_none(patterns: &[String]) -> String {
    if patterns.is_empty() {
        "nothing".to_string()
    } else {
        patterns.join(", ")
    }
}

/// The denial for one written path, or `None` when the path may be written.
fn check_target(ctx: &StepContext, target: &Target) -> Option<Decision> {
    let paths = match resolve(&ctx.root, target.cwd.as_deref(), &target.raw) {
        Ok(paths) => paths,
        Err(ResolveError::Path(PathError::OutsideRoot { raw })) => {
            return Some(deny(
                format!("`{raw}` is outside the repository {}.", ctx.root),
                format!("Use a path inside {}.", ctx.root),
            ));
        }
        Err(ResolveError::Path(PathError::Home { raw })) => {
            return Some(deny(
                format!(
                    "`{raw}` starts with `~`, which the core does not expand, so it is not known to be inside the repository {}.",
                    ctx.root
                ),
                format!("Use a path inside {}.", ctx.root),
            ));
        }
        #[cfg(unix)]
        Err(ResolveError::Disk(reason)) => {
            return Some(deny(
                reason,
                format!(
                    "Use the file's real path inside {}, or fix the symlink.",
                    ctx.root
                ),
            ));
        }
    };
    for path in paths.text.iter().chain([&paths.link, &paths.target]) {
        if !glob::any_match(&ctx.frozen, path) {
            continue;
        }
        let allowed = if ctx.may_write.is_empty() {
            "then call next to see the open step".to_string()
        } else {
            format!(
                "and change files inside {}, then call done",
                ctx.may_write.join(", ")
            )
        };
        let joiner = if ctx.may_write.is_empty() { ", " } else { " " };
        return Some(deny(
            format!(
                "`{path}` is frozen in step `{}`; frozen files stay as they are.",
                ctx.step
            ),
            format!("Leave `{path}` unchanged{joiner}{allowed}."),
        ));
    }
    for path in [&paths.link, &paths.target] {
        if glob::any_match(&ctx.harness_owned, path) || glob::any_match(&ctx.may_write, path) {
            continue;
        }
        let (reason, next) = if ctx.may_write.is_empty() {
            (
                format!(
                    "Step `{}` may write no files; `{path}` is outside it.",
                    ctx.step
                ),
                "Do not write files in this step; call next to see the open step.".to_string(),
            )
        } else {
            let allowed = ctx.may_write.join(", ");
            (
                format!(
                    "Step `{}` may write only {allowed}; `{path}` is outside it.",
                    ctx.step
                ),
                format!("Write only inside {allowed}, or call next to see the open step."),
            )
        };
        return Some(deny(reason, next));
    }
    None
}

/// Finds the runs by session.
pub trait RunLookup {
    /// The session that started `session`, if any.
    fn parent_of(&self, session: &str) -> Option<String>;
    /// The open step of the run held by `session`. `Some` only for the
    /// session that holds the run.
    fn step_of(&self, session: &str) -> Option<StepContext>;
}

/// Decides a call from `session`, or from the nearest ancestor that holds a
/// run. A session with no run in its chain is not governed: allow. A chain
/// that loops or is deeper than 32 sessions is denied.
pub fn decide_for_session(
    runs: &impl RunLookup,
    session: &str,
    tool: &str,
    args: &Value,
) -> Decision {
    let mut current = session.to_string();
    for _ in 0..=MAX_SESSION_DEPTH {
        if let Some(ctx) = runs.step_of(&current) {
            return decide(&ctx, tool, args);
        }
        match runs.parent_of(&current) {
            Some(parent) => current = parent,
            None => return Decision::Allow,
        }
    }
    deny(
        "Cannot find the run of this session.".into(),
        "Start the subagent from the session that holds the run.".into(),
    )
}
