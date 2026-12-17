//! Shared model defaults for configuration and repository setup.

pub const DEFAULT_MODELS: &str = r#"{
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
}"#;

pub const JEV: &str = "typesafe-ai/jev";
