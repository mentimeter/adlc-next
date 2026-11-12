//! A blocking OpenAI-compatible chat-completions client. No redirects or header logging.

use crate::{ApiKey, ModelReply, ModelRequest, Provider, ProviderError, Usage};
use serde_json::{Value, json};
use std::net::IpAddr;
use std::time::Duration;
use ureq::http::Uri;

pub struct GatewayProvider {
    key: ApiKey,
    base: String,
    agent: ureq::Agent,
}

impl GatewayProvider {
    pub const BASE_ENV: &str = "ADLC_AI_GATEWAY_URL";

    pub fn from_env() -> Result<Self, ProviderError> {
        let key = ApiKey::from_env().ok_or(ProviderError::NoKey)?;
        let base = match std::env::var(Self::BASE_ENV) {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => "https://ai-gateway.vercel.sh/v1".into(),
            Err(_) => return Err(base_error()),
        };
        Self::new(key, &base)
    }

    pub fn new(key: ApiKey, base: &str) -> Result<Self, ProviderError> {
        let uri: Uri = base.parse().map_err(|_| base_error())?;
        let host = uri.host().ok_or_else(base_error)?;
        let loopback = host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        let allowed_scheme =
            uri.scheme_str() == Some("https") || (uri.scheme_str() == Some("http") && loopback);
        if !allowed_scheme
            || uri.authority().is_some_and(|a| a.as_str().contains('@'))
            || uri.query().is_some()
            || base.contains('#')
        {
            return Err(base_error());
        }
        let mut config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            // A redirect must not forward the bearer key to a different destination.
            .max_redirects(0)
            .max_redirects_will_error(false);
        if loopback {
            config = config.proxy(None);
        }
        Ok(Self {
            key,
            base: base.trim_end_matches('/').into(),
            agent: config.build().into(),
        })
    }

    /// Use at the final output/log boundary as well as inside the HTTP client.
    pub fn scrub_value(&self, value: &Value) -> Value {
        self.key.scrub_value(value)
    }
}

fn base_error() -> ProviderError {
    ProviderError::Transport("Set ADLC_AI_GATEWAY_URL to an HTTPS base URL without credentials, query or fragment; plain HTTP is allowed only on loopback.".into())
}

impl Provider for GatewayProvider {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        let mut body = json!({
            "model": request.model.as_str(),
            "messages": [{"role":"system","content":request.system},{"role":"user","content":request.packet}],
            "response_format": {"type":"json_schema","json_schema":{"name":"adlc_answer","strict":true,"schema":request.schema}}
        });
        if let Some(effort) = &request.effort {
            body["reasoning_effort"] = json!(effort);
        }
        // Never include ureq errors: they may contain peer-controlled text or a header.
        let mut response = self
            .agent
            .post(format!("{}/chat/completions", self.base))
            .header("Authorization", self.key.bearer())
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|_| ProviderError::Transport("The AI Gateway request failed.".into()))?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .with_config()
            .limit(2 * 1024 * 1024)
            .read_to_string()
            .map_err(|_| {
                if (200..300).contains(&status) {
                    bad_with_next("Cannot read the AI Gateway reply (limit 2 MiB).", None,
                        "Check the connection and keep replies within the 2 MiB read limit. Recover billing information before another paid call.")
                } else {
                    ProviderError::Transport(
                        "Cannot read the AI Gateway reply (limit 2 MiB).".into(),
                    )
                }
            })?;
        if !(200..300).contains(&status) {
            // Decode error JSON before scrubbing too, so escaped copies cannot survive.
            let body = match serde_json::from_str::<Value>(&text) {
                Ok(value) => self.key.scrub_value(&value).to_string(),
                Err(_) => self.key.scrub(&text),
            };
            return Err(ProviderError::Http { status, body });
        }
        let value: Value = serde_json::from_str(&text)
            .map_err(|_| bad("The AI Gateway reply is not JSON.", None))?;
        // A 2xx can be billed even if the answer is unusable. Preserve usage before
        // parsing content or metadata so the caller can still write spend evidence.
        let usage = read_usage(&value);
        let bad_metadata = |message| bad(message, usage.clone());
        let bad_answer = |message| {
            bad_with_next(
                message,
                usage.clone(),
                "Use a model that supports the requested JSON schema.",
            )
        };
        let parsed_usage = usage
            .clone()
            .ok_or_else(|| bad_metadata("The AI Gateway reply has no readable usage."))?;
        let content = value["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| bad_answer("The AI Gateway reply has no JSON message content."))?;
        let answer: Value = serde_json::from_str(content)
            .map_err(|_| bad_answer("The model's answer is not JSON."))?;
        let model = value["model"]
            .as_str()
            .ok_or_else(|| bad_metadata("The AI Gateway reply has no model id."))?;
        Ok(ModelReply {
            answer: self.key.scrub_value(&answer),
            usage: parsed_usage,
            model: self.key.scrub(model),
            id: value["id"].as_str().map(|s| self.key.scrub(s)),
        })
    }
}

fn read_usage(value: &Value) -> Option<Usage> {
    let usage = &value["usage"];
    Some(Usage {
        tokens_in: usage["prompt_tokens"].as_u64()?,
        tokens_out: usage["completion_tokens"].as_u64()?,
        cost_usd: usage
            .get("cost")
            .or_else(|| usage.get("cost_usd"))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0),
    })
}

fn bad(message: &str, usage: Option<Usage>) -> ProviderError {
    bad_with_next(
        message,
        usage,
        "Check that the gateway returns JSON with usage and model metadata. Recover billing information before another paid call.",
    )
}

fn bad_with_next(message: &str, usage: Option<Usage>, next: &'static str) -> ProviderError {
    ProviderError::BadReply {
        message: message.into(),
        usage,
        next,
    }
}
