//! A key can authorize a request, but cannot format or serialize its contents.

use serde_json::Value;
use std::fmt;

pub struct ApiKey(String);

impl ApiKey {
    pub const ENV: &str = "AI_GATEWAY_API_KEY";

    pub fn new(value: String) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            None
        } else {
            Some(Self(value.into()))
        }
    }

    pub fn from_env() -> Option<Self> {
        #[cfg(feature = "stub")]
        if crate::stub::provider_env_disabled() {
            return None;
        }
        std::env::var(Self::ENV).ok().and_then(Self::new)
    }

    pub fn judge_from_env() -> Option<Self> {
        #[cfg(feature = "stub")]
        if crate::stub::provider_env_disabled() {
            return None;
        }
        std::env::var(crate::judge_endpoint::KEY_ENV)
            .ok()
            .and_then(Self::new)
    }

    pub fn scrub_ordered(keys: &[&Self], text: &str, marker: &str) -> String {
        let mut keys = keys.to_vec();
        keys.sort_by_key(|key| std::cmp::Reverse(key.len()));
        keys.into_iter().fold(text.to_owned(), |text, key| {
            key.scrub_with_marker(&text, marker)
        })
    }

    pub fn scrub(&self, text: &str) -> String {
        self.scrub_with_marker(text, "<redacted>")
    }

    /// Replace only the key value, without rewriting markers already in the input.
    pub fn scrub_with_marker(&self, text: &str, marker: &str) -> String {
        text.replace(&self.0, marker)
    }

    /// Scrub after JSON decoding too: the server may escape characters in an echo.
    pub fn scrub_value(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => Value::String(self.scrub(s)),
            Value::Array(list) => Value::Array(list.iter().map(|v| self.scrub_value(v)).collect()),
            Value::Object(obj) => Value::Object(
                obj.iter()
                    .map(|(k, v)| (self.scrub(k), self.scrub_value(v)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn bearer(&self) -> String {
        format!("Bearer {}", self.0)
    }

    pub(crate) fn header_is_safe(&self) -> bool {
        !self
            .0
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\\'))
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}
impl fmt::Display for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}
