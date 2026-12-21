//! The provider boundary and a deterministic stand-in with recorded requests.

use crate::ModelId;
use serde_json::Value;
use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct ModelRequest {
    pub model: ModelId,
    pub effort: Option<String>,
    pub system: String,
    pub packet: String,
    pub schema: Value,
    pub timeout: std::time::Duration,
}

#[derive(Debug, Clone)]
pub struct Usage {
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct ModelReply {
    pub answer: Value,
    pub usage: Usage,
    pub model: String,
    pub id: Option<String>,
}

#[derive(Debug, Clone)]
pub enum ProviderError {
    NoKey,
    HarnessRole,
    /// Retain the paid result so evidence can be recovered without another call.
    Spend {
        result: Box<Result<ModelReply, ProviderError>>,
        cause: String,
    },
    Http {
        status: u16,
        body: String,
    },
    Transport {
        message: String,
        next: &'static str,
    },
    Timeout {
        call_limit: std::time::Duration,
        message: String,
        next: &'static str,
    },
    BadReply {
        message: String,
        usage: Option<Usage>,
        next: &'static str,
    },
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HarnessRole => {
                f.write_str("Dispatch this role through the harness, not a provider.")
            }
            Self::Spend { result, cause } => {
                write!(f, "Cannot append spend.jsonl ({cause}). ")?;
                if let Err(Self::BadReply { message, .. }) = result.as_ref() {
                    write!(f, "The paid reply was unusable: {message} ")?;
                }
                f.write_str("Make the run folder writable and recover the saved result. Do not retry the call; it was already paid.")
            }
            Self::NoKey => f.write_str("No model provider is set. Use the harness route."),
            Self::Http { status, body } => write!(
                f,
                "The model provider returned HTTP {status}: {body}. Check the model id, then retry."
            ),
            Self::Transport { message, next } | Self::Timeout { message, next, .. } => {
                write!(f, "{message} {next}")
            }
            Self::BadReply { message, .. } => write!(f, "{message} {}", self.next_action()),
        }
    }
}
impl std::error::Error for ProviderError {}

impl ProviderError {
    pub fn next_action(&self) -> &'static str {
        match self {
            Self::HarnessRole => "Dispatch this role through the harness.",
            Self::Spend { .. } => {
                "Make the run folder writable and save the paid reply. Do not repeat the provider call."
            }
            Self::NoKey => "Use the harness route.",
            Self::Http { .. } => "Check the model id, then retry.",
            Self::Transport { next, .. } | Self::Timeout { next, .. } => next,
            Self::BadReply { next, .. } => next,
        }
    }
}

pub trait Provider: Send + Sync {
    /// Whether a spend line names the model of the reply instead of the requested model.
    fn spend_uses_reply_model(&self) -> bool {
        false
    }
    fn scrub_value(&self, value: &Value) -> Value {
        value.clone()
    }
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError>;
}

pub struct ScriptedProvider {
    replies: Mutex<VecDeque<Result<ModelReply, ProviderError>>>,
    requests: Mutex<Vec<ModelRequest>>,
}

impl ScriptedProvider {
    pub fn new(replies: Vec<Result<ModelReply, ProviderError>>) -> Self {
        Self {
            replies: Mutex::new(replies.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    pub fn requests(&self) -> Vec<ModelRequest> {
        self.requests
            .lock()
            .expect("scripted requests lock")
            .clone()
    }
}

impl Provider for ScriptedProvider {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        self.requests
            .lock()
            .expect("scripted requests lock")
            .push(request.clone());
        self.replies
            .lock()
            .expect("scripted replies lock")
            .pop_front()
            .unwrap_or_else(|| {
                Err(ProviderError::BadReply {
                    message: "Add another reply to the scripted provider.".into(),
                    usage: None,
                    next: "Add another reply to the scripted provider.",
                })
            })
    }
}
