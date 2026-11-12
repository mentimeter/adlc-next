//! The `tool-before` decision.

use serde_json::Value;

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
        todo!("issue #3")
    }
}

/// True when no `mayWrite` pattern matches every path.
pub fn is_narrow(may_write: &[String]) -> bool {
    todo!("issue #3")
}

/// Decides one tool call against the open step.
pub fn decide(ctx: &StepContext, tool: &str, args: &Value) -> Decision {
    todo!("issue #3")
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
/// run. A session with no run in its chain is not governed: allow.
pub fn decide_for_session(
    runs: &impl RunLookup,
    session: &str,
    tool: &str,
    args: &Value,
) -> Decision {
    todo!("issue #3")
}
