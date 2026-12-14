//! Shared model defaults for configuration and repository setup.

pub const DEFAULT_MODELS: &str = r#"{
  "strengths": {
    "cheap": "openai/gpt-6-luna",
    "mid": ["anthropic/claude-sonnet-5.5", "openai/gpt-6.2-sol"],
    "frontier": "anthropic/claude-opus-5.5"
  },
  "virtualFamilies": []
}"#;

pub const JEV: &str = "typesafe-ai/jev";
