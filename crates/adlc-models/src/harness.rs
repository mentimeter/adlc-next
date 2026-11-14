//! Harness naming facts supplied by the adapter, never inferred by the core.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Harness {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,
    pub model_naming: ModelNaming,
    pub agents: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelNaming {
    ProviderPrefix,
    Gateway,
}

impl Harness {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let report: Self = serde_json::from_value(value.clone())
            .map_err(|e| format!("Invalid harness report: {e}"))?;
        let name = |s: &str| !s.is_empty() && !s.chars().any(char::is_whitespace);
        if report
            .model_provider
            .as_deref()
            .is_some_and(|s| !name(s) || s.contains('/'))
            || report.agents.iter().any(|s| !name(s))
            || report
                .default_agent
                .as_ref()
                .is_some_and(|s| !report.agents.contains(s))
        {
            return Err("Invalid harness report: use non-empty names without whitespace, a provider without slashes, and a defaultAgent listed in agents.".into());
        }
        Ok(report)
    }
}

/// Build a harness-ready packet. Missing naming facts always name a repair action.
pub fn harness_dispatch(
    harness: Option<&Harness>,
    role: &str,
    gateway_model: Option<&str>,
    effort: Option<&str>,
    brief: &str,
) -> Value {
    let mut unmapped = Vec::new();
    let mut missing = |field, reason, next| {
        unmapped.push(json!({"field":field,"reason":reason,"next":next}));
    };
    let model = match (gateway_model, harness) {
        (None, _) => {
            missing(
                "model",
                "The harness does not support a model per dispatch.",
                "Use an adapter with modelPerDispatch support, then start a new run.",
            );
            None
        }
        (Some(_), None) => {
            missing(
                "model",
                "The adapter did not report harness naming.",
                "Update the adapter to report harness naming, then call next.",
            );
            None
        }
        (Some(model), Some(harness)) => match harness.model_naming {
            ModelNaming::Gateway => Some(model.to_string()),
            ModelNaming::ProviderPrefix => match &harness.model_provider {
                Some(provider) => Some(format!("{provider}/{model}")),
                None => {
                    missing(
                        "model",
                        "The adapter did not report a model provider.",
                        "Set modelProvider in the adapter config or select a session model with a provider, then call next.",
                    );
                    None
                }
            },
        },
    };
    let agent = harness.and_then(|harness| {
        if harness.agents.iter().any(|agent| agent == role) {
            Some(role)
        } else {
            harness.default_agent.as_deref()
        }
    });
    if agent.is_none() {
        let (reason, next) = if harness.is_none() {
            (
                "The adapter did not report harness agents.",
                "Update the adapter to report harness agents, then call next.",
            )
        } else {
            (
                "The harness has no agent for this role or default agent.",
                "Report the role in harness.agents or a defaultAgent listed in harness.agents, then call next.",
            )
        };
        missing("agent", reason, next);
    }
    let brief = if agent == Some(role) {
        brief.to_string()
    } else {
        format!("Act as the {role} for this run. {brief}")
    };
    json!({"role":role,"gatewayModel":gateway_model,"model":model,"agent":agent,
        "effort":effort,"brief":brief,"unmapped":if unmapped.is_empty() { None } else { Some(unmapped) }})
}
