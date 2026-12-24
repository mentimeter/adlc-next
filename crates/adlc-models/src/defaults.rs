//! Shared model defaults for configuration and repository setup.

pub const DEFAULT_MODELS: &str = r#"{
  "strengths": {
    "cheap": ["openai/gpt-6-luna", "anthropic/claude-sonnet-5.5", "google/gemini-4-argon", "deepseek/deepseek-v4.1-flash-1214"],
    "mid": ["anthropic/claude-sonnet-5.5", "openai/gpt-6.2-sol", "google/gemini-4-argon", "deepseek/deepseek-v4.1-flash-1214"],
    "frontier": ["anthropic/claude-opus-5.5", "openai/gpt-6.2-sol", "google/gemini-4-argon", "deepseek/deepseek-v4.1-flash-1214"]
  },
  "roles": {
    "planner": "anthropic/claude-opus-5.5",
    "builder": "anthropic/claude-sonnet-5.5",
    "reviewer.correctness": {"model": "deepseek/deepseek-v4.1-flash-1214", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.contract": {"model": "deepseek/deepseek-v4.1-flash-1214", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.security": {"model": "anthropic/claude-sonnet-5.5", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.tests": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.dismissal": {"model": "openai/gpt-6.2-sol", "fallback": "google/gemini-4-argon"},
    "verifier": "deepseek/deepseek-v4.1-flash-1214",
    "fixer": "anthropic/claude-sonnet-5.5",
    "second-opinion": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
    "premortem": "openai/gpt-6.1-terra",
    "approver": "openai/gpt-6.2-sol",
    "tour": "anthropic/claude-sonnet-5.5"
  },
  "virtualFamilies": []
}"#;

/// Every earlier value of [`DEFAULT_MODELS`], oldest first. `init` once copied each of them
/// into repositories. Add the current set here each time the defaults change.
pub const EARLIER_DEFAULT_MODELS: &[&str] = &[
    r#"{
  "strengths": {
    "cheap": "openai/gpt-6-luna",
    "mid": ["openai/gpt-6.1-sol", "anthropic/claude-sonnet-5.5"],
    "frontier": "anthropic/claude-opus-5.5"
  }
}"#,
    r#"{
  "strengths": {
    "cheap": "openai/gpt-6-luna",
    "mid": ["openai/gpt-6.2-sol", "anthropic/claude-sonnet-5.5"],
    "frontier": "anthropic/claude-opus-5.5"
  }
}"#,
    r#"{
  "strengths": {
    "cheap": "openai/gpt-6-luna",
    "mid": ["openai/gpt-6.2-sol", "anthropic/claude-sonnet-5.5"],
    "frontier": "anthropic/claude-opus-5.5"
  },
  "virtualFamilies": []
}"#,
    r#"{
  "strengths": {
    "cheap": "openai/gpt-6-luna",
    "mid": ["anthropic/claude-sonnet-5.5", "openai/gpt-6.2-sol"],
    "frontier": "anthropic/claude-opus-5.5"
  },
  "virtualFamilies": []
}"#,
    r#"{
  "strengths": {
    "cheap": "openai/gpt-6-luna",
    "mid": ["anthropic/claude-sonnet-5.5", "openai/gpt-6.2-sol"],
    "frontier": "anthropic/claude-opus-5.5"
  },
  "roles": {
    "planner": "anthropic/claude-opus-5.5",
    "builder": "anthropic/claude-sonnet-5.5",
    "reviewer.security": {"model": "anthropic/claude-sonnet-5.5", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.tests": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.dismissal": {"model": "openai/gpt-6.2-sol", "fallback": "google/gemini-4-argon"},
    "verifier": "openai/gpt-6.2-sol",
    "fixer": "anthropic/claude-sonnet-5.5",
    "second-opinion": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
    "premortem": "openai/gpt-6.1-terra",
    "approver": "openai/gpt-6.2-sol",
    "tour": "anthropic/claude-sonnet-5.5"
  },
  "virtualFamilies": []
}"#,
    r#"{
  "strengths": {
    "cheap": "openai/gpt-6-luna",
    "mid": ["anthropic/claude-sonnet-5.5", "openai/gpt-6.2-sol"],
    "frontier": "anthropic/claude-opus-5.5"
  },
  "roles": {
    "planner": "anthropic/claude-opus-5.5",
    "builder": "anthropic/claude-sonnet-5.5",
    "reviewer.correctness": {"model": "deepseek/deepseek-v4.1-flash-1214", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.contract": {"model": "deepseek/deepseek-v4.1-flash-1214", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.security": {"model": "anthropic/claude-sonnet-5.5", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.tests": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.dismissal": {"model": "openai/gpt-6.2-sol", "fallback": "google/gemini-4-argon"},
    "verifier": "deepseek/deepseek-v4.1-flash-1214",
    "fixer": "anthropic/claude-sonnet-5.5",
    "second-opinion": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
    "premortem": "openai/gpt-6.1-terra",
    "approver": "openai/gpt-6.2-sol",
    "tour": "anthropic/claude-sonnet-5.5"
  },
  "virtualFamilies": []
}"#,
    r#"{
  "strengths": {
    "cheap": "openai/gpt-6-luna",
    "mid": ["anthropic/claude-sonnet-5.5", "openai/gpt-6.2-sol"],
    "frontier": "anthropic/claude-opus-5.5"
  },
  "roles": {
    "planner": "anthropic/claude-opus-5.5",
    "builder": "anthropic/claude-sonnet-5.5",
    "reviewer.correctness": {"model": "deepseek/deepseek-v4.1-flash-1214", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.contract": {"model": "deepseek/deepseek-v4.1-flash-1214", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.security": {"model": "anthropic/claude-sonnet-5.5", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.tests": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
    "reviewer.dismissal": {"model": "openai/gpt-6.2-sol", "fallback": "google/gemini-4-argon"},
    "reviewer.fix": "mid",
    "verifier": "deepseek/deepseek-v4.1-flash-1214",
    "fixer": "anthropic/claude-sonnet-5.5",
    "second-opinion": {"model": "google/gemini-4-argon", "fallback": "openai/gpt-6.2-sol"},
    "premortem": "openai/gpt-6.1-terra",
    "approver": "openai/gpt-6.2-sol",
    "tour": "anthropic/claude-sonnet-5.5"
  },
  "virtualFamilies": []
}"#,
];

/// Whether `models` equals an earlier built-in set, compared as JSON values.
pub fn is_earlier_default(models: &serde_json::Value) -> bool {
    EARLIER_DEFAULT_MODELS.iter().any(|text| {
        serde_json::from_str::<serde_json::Value>(text).is_ok_and(|earlier| earlier == *models)
    })
}
