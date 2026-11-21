//! Judge endpoint routing and key redaction.

use crate::{ApiKey, GatewayProvider, ModelId, ModelReply, ModelRequest, Provider, ProviderError};
use serde_json::Value;
use std::time::Instant;

pub const URL_ENV: &str = "ADLC_JUDGE_URL";
pub const KEY_ENV: &str = "ADLC_JUDGE_API_KEY";
pub const MODEL_ENV: &str = "ADLC_JUDGE_MODEL";

fn valid_endpoint_url(url: &str, allow_loopback: bool) -> bool {
    crate::curl::validate_base(url).is_ok()
        && (url.starts_with("https://") || allow_loopback && url.starts_with("http://"))
}

struct Endpoint {
    base: String,
    key: ApiKey,
    model: String,
    selected: ModelId,
    host: String,
    valid: bool,
    deadline: Option<Instant>,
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
        let endpoint = url.zip(key.and_then(ApiKey::new)).map(|(url, key)| {
            let model = std::env::var(MODEL_ENV)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "jev-latest".into());
            let valid_model = !model.is_empty()
                && model.len() <= 128
                && !model.chars().any(|c| c.is_whitespace() || c.is_control());
            let valid = valid_model
                && valid_endpoint_url(&url, cfg!(feature = "stub"))
                && crate::curl::validate_key(&key).is_ok();
            let host = if crate::curl::validate_base(&url).is_ok() {
                url.split_once("://")
                    .and_then(|(_, rest)| rest.split('/').next())
                    .unwrap_or("invalid endpoint")
                    .to_owned()
            } else {
                "invalid endpoint".into()
            };
            let selected = ModelId::parse(&format!("judge-endpoint/{model}"))
                .unwrap_or_else(|_| ModelId::parse("judge-endpoint/invalid").expect("valid id"));
            let base = url.trim_end_matches('/');
            let base = base
                .strip_suffix("/v1/systemone")
                .or_else(|| base.strip_suffix("/v1"))
                .unwrap_or(base)
                .to_owned();
            Endpoint {
                base,
                key,
                model,
                selected,
                host,
                valid,
                deadline: None,
            }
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
            endpoint.deadline = Some(endpoint.deadline.map_or(deadline, |old| old.min(deadline)));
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

impl Provider for JudgeProvider {
    fn deadline(&self) -> Option<Instant> {
        self.gateway
            .as_ref()
            .and_then(Provider::deadline)
            .or_else(|| {
                self.endpoint
                    .as_ref()
                    .and_then(|endpoint| endpoint.deadline)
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
            .map(|endpoint| (endpoint.selected.clone(), self.scrub(&endpoint.host)))
    }
    fn send_system_one(
        &self,
        request: &ModelRequest,
        ask: &crate::SystemOneAsk,
        deadline: Option<Instant>,
    ) -> Result<ModelReply, ProviderError> {
        let result = (|| {
            let endpoint = self.endpoint.as_ref().ok_or(ProviderError::NoKey)?;
            if !endpoint.valid {
                return Err(ProviderError::Transport {
                    message: "The judge endpoint settings are invalid.".into(),
                    next: "Set ADLC_JUDGE_URL to an HTTPS base and ADLC_JUDGE_MODEL to a valid model.",
                });
            }
            let body = serde_json::json!({"model": endpoint.model, "state": ask.state, "questions": ask.questions});
            let curl = crate::curl::build_request(
                &endpoint.key,
                &endpoint.base,
                "v1/systemone",
                Some(&body),
                request.timeout,
            )?;
            let deadline = match (deadline, endpoint.deadline) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let (status, text) = crate::curl::send_until(
                &crate::curl::curl_program(),
                &curl,
                &endpoint.key,
                deadline,
                &|text| self.scrub(text),
            )?;
            if !(200..300).contains(&status) {
                let body = serde_json::from_str::<Value>(&text)
                    .map(|v| self.scrub_json(&v).to_string())
                    .unwrap_or_else(|_| self.scrub(&text));
                return Err(ProviderError::Http { status, body });
            }
            let bad = |message: &str, usage| ProviderError::BadReply {
                message: message.into(),
                usage,
                next: "Check the judge endpoint reply and recover billing information before retrying.",
            };
            let value: Value = serde_json::from_str(&text)
                .map_err(|_| bad("The judge endpoint reply is not JSON.", None))?;
            let usage = value.get("usage").and_then(|u| {
                let cost_usd = u["cost"].as_f64().filter(|n| n.is_finite() && *n >= 0.0);
                let tokens_in = u["input_tokens"].as_u64();
                let tokens_out = u["output_tokens"].as_u64();
                if cost_usd.is_none() && (tokens_in.is_none() || tokens_out.is_none()) {
                    return None;
                }
                Some(crate::Usage {
                    tokens_in: tokens_in.unwrap_or(0),
                    tokens_out: tokens_out.unwrap_or(0),
                    cost_usd,
                })
            });
            let parsed = usage
                .clone()
                .ok_or_else(|| bad("The judge endpoint reply has no readable usage.", None))?;
            let answers = value.get("answers").cloned().unwrap_or(Value::Null);
            let model = value["model"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("judge-endpoint/{}", endpoint.model));
            let mut model = self.scrub(&model);
            if model.len() > 128 {
                let mut end = 128;
                while !model.is_char_boundary(end) {
                    end -= 1;
                }
                model.truncate(end);
            }
            Ok(ModelReply {
                answer: serde_json::json!({"answers": answers, "questions": ask.questions}),
                usage: parsed,
                model,
                id: value["id"].as_str().map(str::to_owned),
            })
        })();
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
        assert!(super::valid_endpoint_url(
            "https://example.test/other",
            false
        ));
        assert!(!super::valid_endpoint_url(
            "http://example.test/other",
            true
        ));
    }
}
