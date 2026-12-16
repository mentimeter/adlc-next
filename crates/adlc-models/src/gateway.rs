//! OpenAI-compatible chat completions through system curl. No redirects or header logging.
//! Curl supplies TLS; static release builds need no C crypto toolchain.

pub use crate::curl::{
    CurlRequest, build_curl_get, build_curl_request, build_curl_request_with_timeout,
};
use crate::{ApiKey, ModelId, ModelReply, ModelRequest, Provider, ProviderError, Usage};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CATALOGUE_TIMEOUT: Duration = Duration::from_secs(10);
// Values identify models explicitly listed as non-language. Older catalogues omit type.
type Catalogue = Result<BTreeMap<String, bool>, ProviderError>;
static CATALOGUES: OnceLock<Mutex<BTreeMap<String, Catalogue>>> = OnceLock::new();
// A short dispatch deadline must not poison discovery for callers with longer budgets.
static DISPATCH_TIMEOUTS: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();

pub struct GatewayProvider {
    key: ApiKey,
    scrub_keys: Vec<ApiKey>,
    base: String,
    curl: OsString,
    deadline: Option<Instant>,
    privacy: bool,
}

impl GatewayProvider {
    pub const BASE_ENV: &str = "ADLC_AI_GATEWAY_URL";
    pub const CURL_ENV: &str = "ADLC_CURL";
    pub const PRIVACY_ENV: &str = "ADLC_AI_GATEWAY_PRIVACY";
    pub const DEFAULT_BASE: &str = "https://ai-gateway.vercel.sh/v1";

    pub fn catalogue_wall_limit() -> Duration {
        crate::curl::wall_limit(CATALOGUE_TIMEOUT)
    }

    pub fn call_wall_limit(strength: crate::Strength) -> Duration {
        crate::curl::wall_limit(strength.timeout())
    }

    pub fn from_env() -> Result<Self, ProviderError> {
        let key = ApiKey::from_env().ok_or(ProviderError::NoKey)?;
        let base = match std::env::var(Self::BASE_ENV) {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => Self::DEFAULT_BASE.into(),
            Err(_) => {
                return Err(ProviderError::Transport {
                    message: "ADLC_AI_GATEWAY_URL is not valid Unicode.".into(),
                    next: "Set ADLC_AI_GATEWAY_URL to an HTTPS base URL.",
                });
            }
        };
        let mut provider = Self::new(key, &base)?;
        match std::env::var(Self::PRIVACY_ENV) {
            Err(std::env::VarError::NotPresent) => {}
            Ok(value) if value.is_empty() => {}
            Ok(value) if value == "1" => provider = provider.with_privacy()?,
            _ => {
                return Err(ProviderError::Transport {
                    message: "ADLC_AI_GATEWAY_PRIVACY is invalid.".into(),
                    next: "Set ADLC_AI_GATEWAY_PRIVACY to 1, or unset it.",
                });
            }
        }
        if let Some(key) = ApiKey::judge_from_env() {
            provider = provider.with_scrub_key(key);
        }
        Ok(provider)
    }

    pub fn new(key: ApiKey, base: &str) -> Result<Self, ProviderError> {
        crate::curl::validate_key(&key)?;
        crate::curl::validate_base(base)?;
        Ok(Self {
            key,
            scrub_keys: Vec::new(),
            base: base.trim_end_matches('/').into(),
            // The absolute path that the route pin holds (contract §8, "Route variables"),
            // never a bare name that a later search path could answer.
            curl: crate::curl::curl_program(),
            deadline: None,
            privacy: false,
        })
    }

    /// Require Vercel's request-level privacy filters on the official endpoint.
    pub fn with_privacy(mut self) -> Result<Self, ProviderError> {
        if !self.serves(Self::DEFAULT_BASE)
            && !(cfg!(feature = "stub") && self.base.starts_with("http://127.0.0.1:"))
        {
            return Err(ProviderError::Transport {
                message: "Gateway privacy requires the official Vercel AI Gateway endpoint.".into(),
                next: "Unset ADLC_AI_GATEWAY_URL or use the official AI Gateway base.",
            });
        }
        self.privacy = true;
        Ok(self)
    }

    /// The host of this gateway's base URL, without the scheme, user information, port or
    /// path, in lower case. `None` when the base has no host.
    pub fn host(&self) -> Option<String> {
        Self::url_host(&self.base)
    }

    /// The host of `url`, without the scheme, user information, port or path, in lower case.
    /// `None` when `url` has no scheme or no host.
    pub fn url_host(url: &str) -> Option<String> {
        let (_, rest) = url.split_once("://")?;
        let authority = rest.split(['/', '?', '#']).next()?;
        let authority = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        let host = if authority.starts_with('[') {
            &authority[..=authority.find(']')?]
        } else {
            authority.split(':').next()?
        };
        (!host.is_empty()).then(|| host.to_ascii_lowercase())
    }

    /// Whether a reported base identifies this gateway, without making a request.
    pub fn serves(&self, url: &str) -> bool {
        fn normalized(base: &str) -> Option<(String, String, Option<u16>, &str)> {
            let (scheme, rest) = base.split_once("://")?;
            let scheme = scheme.to_ascii_lowercase();
            crate::curl::validate_base(&format!("{scheme}://{rest}")).ok()?;
            let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
            let (host, port) = if authority.starts_with('[') {
                let end = authority.find(']')? + 1;
                (&authority[..end], authority[end..].strip_prefix(':'))
            } else {
                authority
                    .split_once(':')
                    .map_or((authority, None), |(host, port)| (host, Some(port)))
            };
            let port = port.and_then(|p| p.parse::<u16>().ok());
            let port = match (scheme.as_str(), port) {
                ("https", Some(443)) | ("http", Some(80)) => None,
                (_, port) => port,
            };
            Some((
                scheme,
                host.to_ascii_lowercase(),
                port,
                path.trim_end_matches('/'),
            ))
        }
        matches!((normalized(&self.base), normalized(url)), (Some(a), Some(b)) if a == b)
    }

    /// Select a curl executable without changing the process environment.
    pub fn with_curl(mut self, program: impl AsRef<std::ffi::OsStr>) -> Self {
        self.curl = program.as_ref().to_owned();
        self
    }

    /// A caller's overall deadline also bounds curl's wall-clock backstop.
    pub fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(self.deadline.map_or(deadline, |old| old.min(deadline)));
        self
    }

    pub fn with_scrub_key(mut self, key: ApiKey) -> Self {
        self.scrub_keys.push(key);
        self
    }

    fn keys(&self) -> Vec<&ApiKey> {
        let mut keys: Vec<_> = std::iter::once(&self.key)
            .chain(self.scrub_keys.iter())
            .collect();
        keys.sort_by_key(|key| std::cmp::Reverse(key.len()));
        keys
    }

    /// Remove provider keys from text before exposing it to a caller.
    pub fn scrub(&self, text: &str) -> String {
        self.keys()
            .into_iter()
            .fold(text.to_owned(), |text, key| key.scrub(&text))
    }

    /// Use at the final output/log boundary as well as inside the HTTP client.
    pub fn scrub_value(&self, value: &Value) -> Value {
        self.keys()
            .into_iter()
            .fold(value.clone(), |value, key| key.scrub_value(&value))
    }

    /// Cache discovery failures too. Holding the lock prevents concurrent duplicate GETs.
    pub fn catalogue(&self) -> Result<BTreeSet<String>, ProviderError> {
        self.catalogue_entries()
            .map(|entries| entries.into_keys().collect())
    }

    /// Bound packet discovery without caching its deadline failure for other callers.
    pub fn lists_for_dispatch(&self, model: &ModelId, deadline: Instant) -> Option<bool> {
        let timeouts = DISPATCH_TIMEOUTS.get_or_init(|| Mutex::new(BTreeSet::new()));
        if timeouts
            .lock()
            .expect("dispatch timeout lock")
            .contains(&self.base)
        {
            // A longer discovery may since have populated the shared cache.
            let cache = CATALOGUES.get()?.try_lock().ok()?;
            return cache
                .get(&self.base)?
                .as_ref()
                .ok()
                .map(|entries| entries.contains_key(model.as_str()));
        }
        let result = self.catalogue_entries_until(Some(deadline));
        if result.is_err() && Instant::now() >= deadline {
            timeouts
                .lock()
                .expect("dispatch timeout lock")
                .insert(self.base.clone());
        }
        result
            .ok()
            .map(|entries| entries.contains_key(model.as_str()))
    }

    fn catalogue_entries(&self) -> Catalogue {
        self.catalogue_entries_until(self.deadline)
    }

    fn catalogue_entries_until(&self, deadline: Option<Instant>) -> Catalogue {
        let deadline = match (deadline, self.deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let timeout = || ProviderError::Timeout {
            call_limit: CATALOGUE_TIMEOUT,
            message: "The model catalogue deadline expired.".into(),
            next: "Check the connection and retry.",
        };
        let mutex = CATALOGUES.get_or_init(|| Mutex::new(BTreeMap::new()));
        let mut cache = if let Some(deadline) = deadline {
            loop {
                match mutex.try_lock() {
                    Ok(cache) => break cache,
                    Err(std::sync::TryLockError::Poisoned(_)) => panic!("gateway catalogue lock"),
                    Err(std::sync::TryLockError::WouldBlock) => {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            return Err(timeout());
                        }
                        std::thread::sleep(remaining.min(Duration::from_millis(10)));
                    }
                }
            }
        } else {
            mutex.lock().expect("gateway catalogue lock")
        };
        if let Some(cached) = cache.get(&self.base) {
            return cached.clone();
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(timeout());
        }
        let result = self.fetch_catalogue(deadline);
        if deadline.is_none_or(|deadline| Instant::now() < deadline) {
            cache.insert(self.base.clone(), result.clone());
        }
        result
    }

    fn fetch_catalogue(&self, deadline: Option<Instant>) -> Catalogue {
        let request = build_curl_get(&self.key, &self.base, "models", CATALOGUE_TIMEOUT)?;
        let (status, text) =
            crate::curl::send_until(&self.curl, &request, &self.key, deadline, &|text| {
                self.scrub(text)
            })?;
        if !(200..300).contains(&status) {
            let body = match serde_json::from_str::<Value>(&text) {
                Ok(value) => self.scrub_value(&value).to_string(),
                Err(_) => self.scrub(&text),
            };
            return Err(ProviderError::Http { status, body });
        }
        let invalid = || ProviderError::Transport {
            message: "The gateway model catalogue is not a list of model ids.".into(),
            next: "Check ADLC_AI_GATEWAY_URL and the gateway's /models response.",
        };
        let value: Value = serde_json::from_str(&text).map_err(|_| invalid())?;
        let mut entries = BTreeMap::new();
        for item in value["data"].as_array().ok_or_else(invalid)? {
            let id = item["id"].as_str().ok_or_else(invalid)?;
            if ModelId::parse(id).is_ok() {
                let non_language = item["type"].as_str().is_some_and(|kind| kind != "language");
                entries
                    .entry(self.scrub(id))
                    .and_modify(|other| *other |= non_language)
                    .or_insert(non_language);
            }
        }
        Ok(entries)
    }
}

impl Provider for GatewayProvider {
    fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn scrub_value(&self, value: &Value) -> Value {
        GatewayProvider::scrub_value(self, value)
    }

    fn lists(&self, model: &ModelId) -> Option<bool> {
        self.catalogue_entries()
            .ok()
            .map(|entries| entries.contains_key(model.as_str()))
    }

    fn lists_as_non_language(&self, model: &ModelId) -> bool {
        self.catalogue_entries()
            .ok()
            .and_then(|entries| entries.get(model.as_str()).copied())
            .unwrap_or(false)
    }

    fn lists_with_deadline(&self, model: &ModelId, deadline: Instant) -> Option<bool> {
        self.catalogue_entries_until(Some(deadline))
            .ok()
            .map(|entries| entries.contains_key(model.as_str()))
    }

    fn lists_as_non_language_with_deadline(&self, model: &ModelId, deadline: Instant) -> bool {
        self.catalogue_entries_until(Some(deadline))
            .ok()
            .and_then(|entries| entries.get(model.as_str()).copied())
            .unwrap_or(false)
    }

    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        self.send_with_deadline(
            request,
            self.deadline
                .unwrap_or_else(|| Instant::now() + crate::curl::wall_limit(request.timeout)),
        )
    }

    fn send_with_deadline(
        &self,
        request: &ModelRequest,
        deadline: Instant,
    ) -> Result<ModelReply, ProviderError> {
        let deadline = self.deadline.map_or(deadline, |old| old.min(deadline));
        let mut body = json!({
            "model": request.model.as_str(),
            "messages": [{"role":"system","content":request.system},{"role":"user","content":request.packet}],
            "response_format": {"type":"json_schema","json_schema":{"name":"adlc_answer","strict":true,"schema":request.schema}}
        });
        if let Some(effort) = &request.effort {
            body["reasoning_effort"] = json!(effort);
        }
        if self.privacy {
            body["providerOptions"] = json!({"gateway": {
                "zeroDataRetention": true,
                "disallowPromptTraining": true
            }});
        }
        let request =
            build_curl_request_with_timeout(&self.key, &self.base, &body, request.timeout)?;
        let (status, text) =
            crate::curl::send_until(&self.curl, &request, &self.key, Some(deadline), &|text| {
                self.scrub(text)
            })?;
        if !(200..300).contains(&status) {
            // Decode error JSON before scrubbing too, so escaped copies cannot survive.
            let body = match serde_json::from_str::<Value>(&text) {
                Ok(value) => self.scrub_value(&value).to_string(),
                Err(_) => self.scrub(&text),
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
            answer: self.scrub_value(&answer),
            usage: parsed_usage,
            model: self.scrub(model),
            id: value["id"].as_str().map(|s| self.scrub(s)),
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
