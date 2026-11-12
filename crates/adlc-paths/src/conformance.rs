//! The replies of `adlc-next conformance glob` and `adlc-next conformance
//! tool-before`. The binary calls these once per input line.

use serde_json::Value;

/// The reply to `{id, pattern, path}`: `{id, match}`. A malformed input gets
/// `{id, error}`, and the error names the missing field.
pub fn glob_reply(input: &Value) -> Value {
    todo!("issue #3")
}

/// The reply to `{id, context, request}`: `{id, decision}`, with `reason` and
/// `next` on a denial. A malformed input gets `{id, error}`, and the error
/// names the missing field.
pub fn tool_before_reply(input: &Value) -> Value {
    todo!("issue #3")
}
