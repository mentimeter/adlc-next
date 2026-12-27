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
    /// What only the owner can do about the refusal. A handover shows it; the agent's
    /// next action stays in `next` and never reaches the owner's question.
    /// Boxed, so a refusal in an error stays small.
    pub owner_fix: Option<Box<String>>,
    /// The agent cannot fix the cause, so it shows the owner the code and the next action word
    /// for word. A refusal for the owner is always relayed.
    pub relayed: bool,
    /// A stale confirmation whose cause and next action the chat text states itself, in place
    /// of the generic text that tells the agent to call `next`.
    pub explained_in_chat: bool,
}

/// The instruction to relay a refusal that the agent cannot fix, for its code.
pub fn relay_text(code: &str) -> String {
    format!(
        "Show the owner the refusal code `{code}` and the next action, word for word, before your own explanation. Do not rewrite them in your own words, and suggest no other command in their place."
    )
}

impl Refusal {
    pub fn new(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            next: next.into(),
            audience: Audience::Agent,
            dispatch: None,
            owner_fix: None,
            relayed: false,
            explained_in_chat: false,
        }
    }

    /// Mark a stale confirmation whose message and next action the chat shows as its text.
    pub fn explained_in_chat(mut self) -> Self {
        self.explained_in_chat = true;
        self
    }

    /// Mark a refusal whose cause the agent cannot fix, such as a run that this binary cannot
    /// continue. The reply then holds `relay`.
    pub fn agent_cannot_fix(mut self) -> Self {
        self.relayed = true;
        self
    }

    /// Attach what only the owner can do about the refusal.
    pub fn with_owner_fix(mut self, fix: impl Into<String>) -> Self {
        self.owner_fix = Some(Box::new(fix.into()));
        self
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

    /// The reply body: `{ ok: false, refusal: { code, message, next, audience } }`. A refusal for
    /// the owner, or one that the agent cannot fix, also holds `relay`.
    pub fn to_json(&self) -> Value {
        let audience = match self.audience {
            Audience::Agent => "agent",
            Audience::Owner => "owner",
        };
        let mut reply = json!({ "ok": false, "refusal": { "code": self.code, "message": self.message, "next": self.next, "audience": audience } });
        if let Some(dispatch) = &self.dispatch {
            reply["refusal"]["dispatch"] = (**dispatch).clone();
        }
        if self.relayed || self.audience == Audience::Owner {
            reply["refusal"]["relay"] = json!(relay_text(self.code));
        }
        reply
    }
}
