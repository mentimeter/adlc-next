//! Harness naming facts supplied by the adapter, never inferred by the core.
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Harness {
    pub model_provider: Option<String>,
    pub model_base_url: Option<String>,
    pub model_naming: ModelNaming,
    pub agents: Vec<String>,
    pub default_agent: Option<String>,
    /// The model the harness runs dispatches on when it cannot pick one per dispatch.
    pub session_model: Option<String>,
    /// The model ids that the harness can run, as gateway ids. A model that the owner names
    /// for a run is matched against them. The core does not store the list.
    pub models: Vec<String>,
}

/// The most model ids that a `harness` report may list.
pub const MAX_MODELS: usize = 2000;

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
                "sessionModel",
                "models",
            ]
            .contains(&field.as_str())
            {
                return Err(invalid(format!(
                    "unknown field `{field}`, expected one of `modelProvider`, `modelBaseURL`, `modelNaming`, `agents`, `defaultAgent`, `sessionModel`, `models`"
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
        let mut models = match object.get("models") {
            None | Some(Value::Null) => vec![],
            Some(Value::Array(list)) => list
                .iter()
                .map(|model| {
                    model
                        .as_str()
                        .filter(|id| crate::ModelId::parse(id).is_ok())
                        .map(str::to_string)
                        .ok_or_else(|| {
                            invalid("`models` must be a list of family/name model ids".into())
                        })
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => {
                return Err(invalid(
                    "`models` must be a list of family/name model ids".into(),
                ));
            }
        };
        if models.len() > MAX_MODELS {
            return Err(invalid(format!(
                "`models` lists more than {MAX_MODELS} ids"
            )));
        }
        models.sort();
        models.dedup();
        let report = Self {
            model_provider: optional_text("modelProvider")?,
            model_base_url: optional_text("modelBaseURL")?.and_then(|base| normalize_base(&base)),
            model_naming,
            agents,
            default_agent: optional_text("defaultAgent")?,
            session_model: optional_text("sessionModel")?,
            models,
        };
        let name = |s: &str| !s.is_empty() && !s.chars().any(char::is_whitespace);
        if report
            .model_provider
            .as_deref()
            .is_some_and(|s| !name(s) || s.contains('/'))
            || report.agents.iter().any(|s| !name(s))
            || report.session_model.as_deref().is_some_and(|s| !name(s))
            || report
                .default_agent
                .as_ref()
                .is_some_and(|s| !report.agents.contains(s))
        {
            return Err("Invalid harness report: use non-empty names without whitespace, a provider without slashes, and a defaultAgent listed in agents.".into());
        }
        Ok(report)
    }

    /// The stored report omits the base and optional names that were not supplied.
    pub fn to_value(&self) -> Value {
        let naming = match self.model_naming {
            ModelNaming::ProviderPrefix => "provider-prefix",
            ModelNaming::Gateway => "gateway",
        };
        let mut value = json!({"modelNaming":naming,"agents":self.agents});
        if let Some(provider) = &self.model_provider {
            value["modelProvider"] = json!(provider);
        }
        if let Some(agent) = &self.default_agent {
            value["defaultAgent"] = json!(agent);
        }
        if let Some(model) = &self.session_model {
            value["sessionModel"] = json!(model);
        }
        value
    }
}

/// Whether `base` is an HTTPS URL without credentials, query, fragment or ambiguous authority
/// syntax.
fn valid_base(base: &str) -> bool {
    if base
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '?' | '#'))
    {
        return false;
    }
    let Some(("https", rest)) = base.split_once("://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let port = if let Some(ipv6) = authority.strip_prefix('[') {
        let Some((host, suffix)) = ipv6.split_once(']') else {
            return false;
        };
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        if suffix.is_empty() {
            None
        } else {
            match suffix.strip_prefix(':') {
                Some(port) => Some(port),
                None => return false,
            }
        }
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return false;
        }
        port
    };
    port.is_none_or(|port| port.parse::<u16>().is_ok())
}

// Keep the reported path while normalizing the origin for comparison.
fn normalize_base(base: &str) -> Option<String> {
    if base.len() > 2048 || !valid_base(base) {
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

/// The next action of the unmapped model without `modelPerDispatch`. It is not a repair.
pub const MODEL_PER_DISPATCH_NEXT: &str = "No repair is needed. Dispatch without a model: the harness uses its own model, and the run records it when the adapter reports it.";

/// The note of the model entry when the harness report has no `sessionModel`.
pub const SESSION_MODEL_UNKNOWN: &str =
    "The adapter did not report the session model, so the run records the model as unknown.";

/// The note on a packet without a harness report, as in the plain CLI.
fn self_dispatch_note(role: &str) -> String {
    format!("No harness agents: act as the {role} yourself, or start a subagent with this brief.")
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
    let mut missing = |field: &str, reason: &str, next: &str| {
        unmapped.push(json!({"field":field,"reason":reason,"next":next}));
    };
    let model = match (gateway_model, harness) {
        (None, _) => {
            // Not a blocker: the harness runs the dispatch on its own model.
            let reason = match harness.map(|h| h.session_model.as_deref()) {
                Some(Some(model)) => format!(
                    "The harness does not support a model per dispatch. It runs the dispatch on its session model `{model}`."
                ),
                // The adapter reported the harness, but not its session model. The run does
                // not guess one.
                Some(None) => format!(
                    "The harness does not support a model per dispatch. {SESSION_MODEL_UNKNOWN}"
                ),
                None => "The harness does not support a model per dispatch.".to_string(),
            };
            missing("model", reason.as_str(), MODEL_PER_DISPATCH_NEXT);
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
    let mut dispatch = json!({"role":role,"gatewayModel":gateway_model,"model":model,"agent":agent,
        "effort":effort,"brief":brief,"unmapped":if unmapped.is_empty() { None } else { Some(unmapped) }});
    if harness.is_none() {
        dispatch["selfDispatch"] = json!(self_dispatch_note(role));
    }
    dispatch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_dispatch_note_only_without_a_harness_report() {
        let none = harness_dispatch(None, "planner", None, None, "Plan.");
        assert_eq!(
            none["selfDispatch"],
            "No harness agents: act as the planner yourself, or start a subagent with this brief."
        );
        let harness =
            Harness::parse(&json!({"modelNaming":"gateway","agents":["planner"]})).unwrap();
        let some = harness_dispatch(Some(&harness), "planner", None, None, "Plan.");
        assert!(some.get("selfDispatch").is_none(), "{some}");
    }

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

    #[test]
    fn without_a_model_per_dispatch_the_model_entry_names_the_session_model_and_no_repair() {
        let harness = Harness::parse(&json!({
            "modelNaming":"gateway", "agents":["general-purpose"],
            "defaultAgent":"general-purpose", "sessionModel":"synthetic-model"
        }))
        .unwrap();
        assert_eq!(harness.to_value()["sessionModel"], "synthetic-model");
        let dispatch = harness_dispatch(Some(&harness), "planner", None, None, "Plan.");
        assert_eq!(dispatch["model"], Value::Null);
        assert_eq!(dispatch["agent"], "general-purpose");
        let unmapped = dispatch["unmapped"].as_array().unwrap();
        assert_eq!(unmapped.len(), 1, "{dispatch}");
        assert_eq!(unmapped[0]["field"], "model");
        assert!(
            unmapped[0]["reason"]
                .as_str()
                .unwrap()
                .contains("session model `synthetic-model`")
        );
        assert_eq!(unmapped[0]["next"], MODEL_PER_DISPATCH_NEXT);
        assert!(!MODEL_PER_DISPATCH_NEXT.contains("start a new run"));
    }

    #[test]
    fn without_a_session_model_the_model_entry_says_the_model_is_unknown() {
        let harness = Harness::parse(&json!({
            "modelNaming":"gateway", "agents":["general-purpose"],
            "defaultAgent":"general-purpose"
        }))
        .unwrap();
        assert!(harness.to_value().get("sessionModel").is_none());
        let dispatch = harness_dispatch(Some(&harness), "planner", None, None, "Plan.");
        let unmapped = dispatch["unmapped"].as_array().unwrap();
        assert_eq!(unmapped.len(), 1, "{dispatch}");
        let reason = unmapped[0]["reason"].as_str().unwrap();
        assert!(reason.contains(SESSION_MODEL_UNKNOWN), "{reason}");
        assert!(!reason.contains("session model `"), "{reason}");
        assert_eq!(unmapped[0]["next"], MODEL_PER_DISPATCH_NEXT);
        // Without a harness report, as in the plain CLI, the note stays as it was.
        let plain = harness_dispatch(None, "planner", None, None, "Plan.");
        assert_eq!(
            plain["unmapped"][0]["reason"],
            "The harness does not support a model per dispatch."
        );
    }

    #[test]
    fn a_session_model_with_whitespace_is_refused() {
        for model in ["", "two words"] {
            let report = json!({"modelNaming":"gateway","agents":["a"],"sessionModel":model});
            assert!(Harness::parse(&report).is_err(), "{model:?}");
        }
        let report = json!({"modelNaming":"gateway","agents":["a"],"sessionModel":7});
        assert!(Harness::parse(&report).is_err());
    }
}
