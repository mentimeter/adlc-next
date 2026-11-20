//! Judge endpoint routing and key redaction.

use crate::{ApiKey, GatewayProvider, ModelId, ModelReply, ModelRequest, Provider, ProviderError};
use serde_json::Value;
use std::time::Instant;

pub const URL_ENV: &str = "ADLC_JUDGE_URL";
pub const KEY_ENV: &str = "ADLC_JUDGE_API_KEY";
pub const MODEL_ENV: &str = "ADLC_JUDGE_MODEL";

fn valid_endpoint_url(url: &str, allow_loopback: bool) -> bool {
    url.trim_end_matches('/').ends_with("/v1")
        && crate::curl::validate_base(url).is_ok()
        && (url.starts_with("https://") || allow_loopback && url.starts_with("http://"))
}

struct Endpoint {
    provider: Result<GatewayProvider, ProviderError>,
    model: ModelId,
    host: String,
}

pub struct JudgeProvider {
    gateway: Option<GatewayProvider>,
    endpoint: Option<Endpoint>,
    gateway_key: Option<ApiKey>,
    endpoint_key: Option<ApiKey>,
}

impl JudgeProvider {
    pub fn from_gateway(gateway: GatewayProvider) -> Self {
        Self {
            gateway: Some(gateway),
            endpoint: None,
            gateway_key: None,
            endpoint_key: None,
        }
    }

    pub fn from_env() -> Result<Self, ProviderError> {
        #[cfg(feature = "stub")]
        if crate::stub::provider_env_disabled() {
            return Err(ProviderError::NoKey);
        }
        let gateway_key = ApiKey::from_env();
        let gateway = GatewayProvider::from_env().ok();
        let url = std::env::var(URL_ENV)
            .ok()
            .filter(|value| !value.trim().is_empty());
        let key = std::env::var(KEY_ENV)
            .ok()
            .filter(|value| !value.trim().is_empty());
        let endpoint_key = key.as_ref().and_then(|value| ApiKey::new(value.clone()));
        let endpoint = url.zip(key).map(|(url, key)| {
            let model_text = std::env::var(MODEL_ENV).ok().filter(|value| !value.trim().is_empty()).unwrap_or_else(|| crate::JEV.into());
            let model = ModelId::parse(&model_text);
            let valid_url = valid_endpoint_url(&url, cfg!(feature = "stub"));
            let invalid = || ProviderError::Transport {
                message: "The judge endpoint settings are invalid.".into(),
                next: "Set ADLC_JUDGE_URL to an HTTPS base ending in /v1 and ADLC_JUDGE_MODEL to a model id.",
            };
            let host = if crate::curl::validate_base(&url).is_ok() {
                url.split_once("://").and_then(|(_, rest)| rest.split('/').next()).unwrap_or("invalid endpoint").to_owned()
            } else { "invalid endpoint".into() };
            let provider = if valid_url && model.is_ok() {
                ApiKey::new(key).ok_or_else(invalid).and_then(|key| GatewayProvider::new(key, &url).map(|mut provider| {
                    if let Some(key) = ApiKey::from_env() { provider = provider.with_scrub_key(key); }
                    provider.with_curl(crate::curl::curl_program())
                }))
            } else { Err(invalid()) };
            Endpoint { provider, model: model.unwrap_or_else(|_| ModelId::parse(crate::JEV).expect("built-in judge id")), host }
        });
        if gateway.is_none() && endpoint.is_none() {
            return Err(ProviderError::NoKey);
        }
        Ok(Self {
            gateway,
            endpoint,
            gateway_key,
            endpoint_key,
        })
    }

    pub fn with_deadline(mut self, deadline: Instant) -> Self {
        self.gateway = self
            .gateway
            .map(|provider| provider.with_deadline(deadline));
        if let Some(endpoint) = &mut self.endpoint {
            endpoint.provider = endpoint.provider.take_deadline(deadline);
        }
        self
    }

    fn scrub(&self, text: &str) -> String {
        let keys: Vec<_> = self
            .gateway_key
            .iter()
            .chain(self.endpoint_key.iter())
            .collect();
        ApiKey::scrub_ordered(&keys, text, "<redacted>")
    }

    fn endpoint_error(error: ProviderError) -> ProviderError {
        const NEXT: &str = "Check ADLC_JUDGE_URL and ADLC_JUDGE_API_KEY, then retry.";
        let message = |text: String| {
            text.replace("ADLC_AI_GATEWAY_URL", "ADLC_JUDGE_URL")
                .replace("AI_GATEWAY_API_KEY", "ADLC_JUDGE_API_KEY")
                .replace("AI Gateway", "judge endpoint")
                .replace("gateway", "judge endpoint")
        };
        match error {
            ProviderError::Http { status, body } => ProviderError::Transport {
                message: format!("Judge endpoint returned HTTP {status}: {body}."),
                next: NEXT,
            },
            ProviderError::Transport { message: text, .. } => ProviderError::Transport {
                message: message(text),
                next: NEXT,
            },
            ProviderError::Timeout {
                call_limit,
                message: text,
                ..
            } => ProviderError::Timeout {
                call_limit,
                message: message(text),
                next: NEXT,
            },
            ProviderError::BadReply {
                message: text,
                usage,
                ..
            } => ProviderError::BadReply {
                message: message(text),
                usage,
                next: NEXT,
            },
            ProviderError::NoKey => ProviderError::Transport {
                message: "The judge endpoint key is missing.".into(),
                next: NEXT,
            },
            other => other,
        }
    }

    fn scrub_json(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.scrub(text)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.scrub_json(item)).collect())
            }
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| (self.scrub(key), self.scrub_json(value)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn scrub_error(&self, error: ProviderError) -> ProviderError {
        match error {
            ProviderError::Http { status, body } => ProviderError::Http {
                status,
                body: self.scrub(&body),
            },
            ProviderError::Transport { message, next } => ProviderError::Transport {
                message: self.scrub(&message),
                next,
            },
            ProviderError::Timeout {
                call_limit,
                message,
                next,
            } => ProviderError::Timeout {
                call_limit,
                message: self.scrub(&message),
                next,
            },
            ProviderError::BadReply {
                message,
                usage,
                next,
            } => ProviderError::BadReply {
                message: self.scrub(&message),
                usage,
                next,
            },
            ProviderError::Spend { result, cause } => ProviderError::Spend {
                result: Box::new(self.scrub_result(*result)),
                cause: self.scrub(&cause),
            },
            other => other,
        }
    }

    fn scrub_result(
        &self,
        result: Result<ModelReply, ProviderError>,
    ) -> Result<ModelReply, ProviderError> {
        result
            .map(|mut reply| {
                reply.answer = self.scrub_value(&reply.answer);
                reply.model = self.scrub(&reply.model);
                reply.id = reply.id.map(|id| self.scrub(&id));
                reply
            })
            .map_err(|error| self.scrub_error(error))
    }
}

trait EndpointDeadline {
    fn take_deadline(&mut self, deadline: Instant) -> Self;
}
impl EndpointDeadline for Result<GatewayProvider, ProviderError> {
    fn take_deadline(&mut self, deadline: Instant) -> Self {
        std::mem::replace(self, Err(ProviderError::NoKey))
            .map(|provider| provider.with_deadline(deadline))
    }
}

impl Provider for JudgeProvider {
    fn deadline(&self) -> Option<Instant> {
        self.gateway
            .as_ref()
            .and_then(Provider::deadline)
            .or_else(|| {
                self.endpoint
                    .as_ref()
                    .and_then(|endpoint| endpoint.provider.as_ref().ok())
                    .and_then(Provider::deadline)
            })
    }
    fn send_with_deadline(
        &self,
        request: &ModelRequest,
        deadline: Instant,
    ) -> Result<ModelReply, ProviderError> {
        self.scrub_result(
            self.gateway
                .as_ref()
                .map_or(Err(ProviderError::NoKey), |provider| {
                    provider.send_with_deadline(request, deadline)
                }),
        )
    }
    fn preferred_judge(&self) -> Option<(ModelId, String)> {
        self.endpoint
            .as_ref()
            .map(|endpoint| (endpoint.model.clone(), self.scrub(&endpoint.host)))
    }
    fn send_preferred_judge(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        let result = match &self.endpoint {
            Some(Endpoint {
                provider: Ok(provider),
                ..
            }) => provider.send(request),
            Some(Endpoint {
                provider: Err(error),
                ..
            }) => Err(error.clone()),
            None => Err(ProviderError::NoKey),
        };
        self.scrub_result(result.map_err(Self::endpoint_error))
    }
    fn scrub_value(&self, value: &Value) -> Value {
        let value = self
            .gateway
            .as_ref()
            .map_or_else(|| value.clone(), |provider| provider.scrub_value(value));
        self.scrub_json(&value)
    }
    fn lists(&self, model: &ModelId) -> Option<bool> {
        self.gateway
            .as_ref()
            .and_then(|provider| provider.lists(model))
    }
    fn lists_as_non_language(&self, model: &ModelId) -> bool {
        self.gateway
            .as_ref()
            .is_some_and(|provider| provider.lists_as_non_language(model))
    }
    fn lists_with_deadline(&self, model: &ModelId, deadline: Instant) -> Option<bool> {
        self.gateway
            .as_ref()
            .and_then(|provider| provider.lists_with_deadline(model, deadline))
    }
    fn lists_as_non_language_with_deadline(&self, model: &ModelId, deadline: Instant) -> bool {
        self.gateway
            .as_ref()
            .is_some_and(|provider| provider.lists_as_non_language_with_deadline(model, deadline))
    }
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        self.scrub_result(
            self.gateway
                .as_ref()
                .map_or(Err(ProviderError::NoKey), |provider| provider.send(request)),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn overlapping_keys_are_scrubbed_longest_first() {
        let short = ["synthetic", "prefix"].join("-");
        let suffix = ["private", "tail"].join("-");
        let long = format!("{short}-{suffix}");
        let provider = super::JudgeProvider {
            gateway: None,
            endpoint: None,
            gateway_key: Some(super::ApiKey::new(short).unwrap()),
            endpoint_key: Some(super::ApiKey::new(long.clone()).unwrap()),
        };
        let output = provider.scrub(&long);
        assert!(!output.contains(&suffix), "{output}");
        let value = super::Provider::scrub_value(&provider, &serde_json::json!({"answer":long}));
        assert!(!value.to_string().contains(&suffix), "{value}");
    }

    #[test]
    fn endpoint_requires_https_except_in_stub_tests() {
        assert!(!super::valid_endpoint_url(
            "http://127.0.0.1:12345/v1",
            false
        ));
        assert!(super::valid_endpoint_url("http://127.0.0.1:12345/v1", true));
        assert!(super::valid_endpoint_url("https://example.test/v1", false));
        assert!(!super::valid_endpoint_url(
            "https://example.test/other",
            false
        ));
    }
}
