//! A refusal always names the next action (contract 7.2).

use serde_json::{Value, json};

/// Who should read a refusal's message and next action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Agent,
    Owner,
}

/// A refusal: a short code, what is wrong, and what to do next.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
    pub next: String,
    pub audience: Audience,
    /// A handoff that the agent runs before it repeats the refused call.
    pub dispatch: Option<Box<Value>>,
}

impl Refusal {
    pub fn new(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            next: next.into(),
            audience: Audience::Agent,
            dispatch: None,
        }
    }

    /// Attach a handoff that the agent runs before it repeats the call.
    pub fn with_dispatch(mut self, dispatch: Value) -> Self {
        self.dispatch = Some(Box::new(dispatch));
        self
    }

    /// Mark text meant to be shown to the owner.
    pub fn for_owner(mut self) -> Self {
        self.audience = Audience::Owner;
        self
    }

    /// Add the default audience to a refusal returned by another crate.
    pub(crate) fn mark_agent(reply: &mut Value) {
        if let Some(refusal) = reply.get_mut("refusal").and_then(Value::as_object_mut) {
            refusal.entry("audience").or_insert(json!("agent"));
        }
    }

    /// The reply body: `{ ok: false, refusal: { code, message, next, audience } }`.
    pub fn to_json(&self) -> Value {
        let audience = match self.audience {
            Audience::Agent => "agent",
            Audience::Owner => "owner",
        };
        let mut reply = json!({ "ok": false, "refusal": { "code": self.code, "message": self.message, "next": self.next, "audience": audience } });
        if let Some(dispatch) = &self.dispatch {
            reply["refusal"]["dispatch"] = (**dispatch).clone();
        }
        reply
    }
}
