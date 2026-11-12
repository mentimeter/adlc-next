//! One provider-call path shared by packet-only roles. Resolve and route before calling.

use crate::{ModelReply, ModelRequest, Provider, ProviderError, Resolution, record};
use serde_json::Value;
use std::path::Path;

/// CLI request parsing lives here so the core only forwards and persists evidence.
pub struct DebugCall {
    role: crate::Role,
    packet: String,
}

impl DebugCall {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let [verb, flag, role, packet @ ..] = args else {
            return Err("Use debug provider --role judge <packet>.".into());
        };
        if verb != "provider" || flag != "--role" || packet.is_empty() {
            return Err("Use debug provider --role judge <packet>.".into());
        }
        let role = crate::Role::parse(role)?;
        if role.reads_repo() {
            return Err("Use the harness for repository roles; debug provider needs judge, reviewer.<id> or second-opinion.".into());
        }
        Ok(Self {
            role,
            packet: packet.join(" "),
        })
    }

    /// Returns the public reply and the log event, both scrubbed at this boundary.
    pub fn invoke(
        &self,
        config: &crate::ModelsConfig,
        provider: &crate::GatewayProvider,
        spend: Option<&Path>,
    ) -> (Value, Value) {
        let resolution = crate::resolve(config, &self.role);
        let schema = serde_json::json!({"type":"object","properties":{"answer":{"type":"string"}},"required":["answer"],"additionalProperties":false});
        let request = role_request(&resolution, &self.packet, schema.clone());
        let result = call_role(
            provider,
            &resolution,
            "debug-provider",
            &self.packet,
            schema,
            spend,
        )
        .and_then(|reply| {
            if reply.answer.as_object().is_some_and(|obj| {
                obj.len() == 1 && obj.get("answer").is_some_and(Value::is_string)
            }) {
                Ok(reply)
            } else {
                Err(ProviderError::BadReply {
                    message:
                        "The debug answer must be an object with one string field named answer."
                            .into(),
                    usage: Some(reply.usage),
                })
            }
        });
        let mut event = serde_json::json!({"kind":"provider-call","role":self.role.as_str(),"request":{"model":request.model.as_str(),"effort":request.effort,"system":request.system,"packet":request.packet,"schema":request.schema}});
        let output = match result {
            Ok(reply) => {
                event["answer"] = reply.answer.clone();
                event["usage"] = serde_json::json!({"tokens_in":reply.usage.tokens_in,"tokens_out":reply.usage.tokens_out,"cost_usd":reply.usage.cost_usd});
                event["model"] = serde_json::json!(reply.model);
                event["id"] = serde_json::json!(reply.id);
                serde_json::json!({"ok":true,"answer":reply.answer,"usage":event["usage"],"model":reply.model,"id":reply.id})
            }
            Err(error) => {
                event["error"] = serde_json::json!(error.to_string());
                serde_json::json!({"ok":false,"refusal":{"code":"provider","message":error.to_string(),"next":"Check AI_GATEWAY_API_KEY, ADLC_AI_GATEWAY_URL and the model configuration, then retry."}})
            }
        };
        (provider.scrub_value(&output), provider.scrub_value(&event))
    }
}

fn role_request(resolution: &Resolution, packet: &str, schema: Value) -> ModelRequest {
    ModelRequest {
        model: resolution.model.clone(),
        effort: resolution.effort.clone(),
        system: format!(
            "Act as {}. Read only the supplied packet. Return one JSON value matching the response schema, without tools or a transcript.",
            resolution.role.as_str()
        ),
        packet: packet.into(),
        schema,
    }
}

pub fn call_role(
    provider: &dyn Provider,
    resolution: &Resolution,
    step: &str,
    packet: &str,
    schema: Value,
    spend: Option<&Path>,
) -> Result<ModelReply, ProviderError> {
    if resolution.role.reads_repo() {
        return Err(ProviderError::BadReply {
            message: "Dispatch repository-reading roles through the harness, not a provider."
                .into(),
            usage: None,
        });
    }
    let request = role_request(resolution, packet, schema);
    let result = provider.send(&request);
    let unknown = crate::Usage {
        tokens_in: 0,
        tokens_out: 0,
        cost_usd: None,
    };
    let usage = match &result {
        Ok(reply) => Some(&reply.usage),
        Err(ProviderError::BadReply { usage, .. }) => Some(usage.as_ref().unwrap_or(&unknown)),
        Err(_) => None,
    };
    if let (Some(path), Some(usage)) = (spend, usage) {
        record(path, step, resolution, usage).map_err(|_| ProviderError::Transport("Cannot append spend.jsonl. Check that the run folder is writable before retrying; the provider call already completed.".into()))?;
    }
    result
}
