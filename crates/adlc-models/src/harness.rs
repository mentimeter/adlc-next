//! Harness naming facts supplied by the adapter, never inferred by the core.
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Harness {
    pub model_provider: Option<String>,
    pub model_base_url: Option<String>,
    pub model_naming: ModelNaming,
    pub agents: Vec<String>,
    pub default_agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelNaming {
    ProviderPrefix,
    Gateway,
}

impl Harness {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let invalid = |message| format!("Invalid harness report: {message}");
        let object = value
            .as_object()
            .ok_or_else(|| invalid("expected an object".into()))?;
        for field in object.keys() {
            if ![
                "modelProvider",
                "modelBaseURL",
                "modelNaming",
                "agents",
                "defaultAgent",
            ]
            .contains(&field.as_str())
            {
                return Err(invalid(format!(
                    "unknown field `{field}`, expected one of `modelProvider`, `modelBaseURL`, `modelNaming`, `agents`, `defaultAgent`"
                )));
            }
        }
        let optional_text = |field| match object.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(invalid(format!("`{field}` must be text or null"))),
        };
        let model_naming = match object.get("modelNaming") {
            Some(Value::String(naming)) => match naming.as_str() {
                "provider-prefix" => ModelNaming::ProviderPrefix,
                "gateway" => ModelNaming::Gateway,
                _ => {
                    return Err(invalid(format!(
                        "unknown variant `{naming}`, expected `provider-prefix` or `gateway`"
                    )));
                }
            },
            None => return Err(invalid("missing field `modelNaming`".into())),
            Some(_) => return Err(invalid("`modelNaming` must be text".into())),
        };
        let agents = object
            .get("agents")
            .ok_or_else(|| invalid("missing field `agents`".into()))?
            .as_array()
            .ok_or_else(|| invalid("`agents` must be a list of text".into()))?
            .iter()
            .map(|agent| {
                agent
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| invalid("`agents` must be a list of text".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let report = Self {
            model_provider: optional_text("modelProvider")?,
            model_base_url: optional_text("modelBaseURL")?.and_then(|base| normalize_base(&base)),
            model_naming,
            agents,
            default_agent: optional_text("defaultAgent")?,
        };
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

    /// The stored report omits optional names that were not supplied.
    pub fn to_value(&self) -> Value {
        let naming = match self.model_naming {
            ModelNaming::ProviderPrefix => "provider-prefix",
            ModelNaming::Gateway => "gateway",
        };
        let mut value = json!({"modelNaming":naming,"agents":self.agents});
        if let Some(provider) = &self.model_provider {
            value["modelProvider"] = json!(provider);
        }
        if let Some(base) = &self.model_base_url {
            value["modelBaseURL"] = json!(base);
        }
        if let Some(agent) = &self.default_agent {
            value["defaultAgent"] = json!(agent);
        }
        value
    }
}

// Keep the path as reported, but normalize the origin before storing it.
fn normalize_base(base: &str) -> Option<String> {
    if base.len() > 2048 || crate::curl::validate_base(base).is_err() {
        return None;
    }
    let (scheme, rest) = base.split_once("://")?;
    let (authority, path) = rest.find('/').map_or((rest, ""), |i| rest.split_at(i));
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']')? + 1;
        (&authority[..end], authority[end..].strip_prefix(':'))
    } else {
        authority
            .split_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)))
    };
    let port = port.and_then(|port| port.parse::<u16>().ok());
    let port = match (scheme, port) {
        ("https", Some(443)) | ("http", Some(80)) | (_, None) => String::new(),
        (_, Some(port)) => format!(":{port}"),
    };
    Some(format!(
        "{scheme}://{}{port}{path}",
        host.to_ascii_lowercase()
    ))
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
                Some(provider) => Some(match effort {
                    Some(effort) => format!("{provider}/{model}#{effort}"),
                    None => format!("{provider}/{model}"),
                }),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_prefix_encodes_effort_as_variant() {
        let harness = Harness::parse(&json!({
            "modelProvider":"bridge", "modelNaming":"provider-prefix",
            "agents":["builder"]
        }))
        .unwrap();
        for (effort, expected) in [
            (Some("high"), "bridge/acme/builder#high"),
            (None, "bridge/acme/builder"),
        ] {
            let dispatch = harness_dispatch(
                Some(&harness),
                "builder",
                Some("acme/builder"),
                effort,
                "Build the change.",
            );
            assert_eq!(dispatch["model"], expected);
            assert_eq!(dispatch["gatewayModel"], "acme/builder");
            assert_eq!(dispatch["effort"], json!(effort));
        }
    }

    #[test]
    fn gateway_naming_does_not_encode_effort() {
        let harness = Harness::parse(&json!({
            "modelNaming":"gateway", "agents":["builder"]
        }))
        .unwrap();
        let dispatch = harness_dispatch(
            Some(&harness),
            "builder",
            Some("acme/builder"),
            Some("high"),
            "Build the change.",
        );
        assert_eq!(dispatch["model"], "acme/builder");
        assert_eq!(dispatch["effort"], "high");
    }
}
