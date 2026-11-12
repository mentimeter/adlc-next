//! A refusal always names the next action (contract 7.2).

use serde_json::{Value, json};

/// A refusal: a short code, what is wrong, and what to do next.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
    pub next: String,
}

impl Refusal {
    pub fn new(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            next: next.into(),
        }
    }

    /// The reply body: `{ ok: false, refusal: { code, message, next } }`.
    pub fn to_json(&self) -> Value {
        json!({ "ok": false, "refusal": { "code": self.code, "message": self.message, "next": self.next } })
    }
}
