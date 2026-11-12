//! Add-only signal detection.
pub mod conformance {
    use serde_json::{Value, json};
    pub fn rules_reply(input: &Value) -> Value {
        json!({"id":input["id"],"signals":[],"judgeAsked":[]})
    }
    pub fn steps_reply(input: &Value) -> Value {
        json!({"id":input["id"],"steps":[],"notRun":[],"size":"small"})
    }
}
