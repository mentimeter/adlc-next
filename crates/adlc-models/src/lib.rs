//! Model roles, routing, spend and the AI Gateway provider of adlc-next.
//! HTTPS uses system curl: no TLS code or C crypto toolchain in the static musl binary.

mod curl;
pub use curl::{
    CURL_FLAG_VERSIONS, MIN_CURL_VERSION, check_curl, curl_program, parse_curl_version,
    resolve_curl,
};

pub mod call;
pub mod config;
pub mod defaults;
pub mod gateway;
pub mod harness;
pub mod judge_endpoint;
pub mod key;
pub mod provider;
pub mod resolve;
pub mod role;
pub mod route;
pub mod spend;
#[cfg(feature = "stub")]
pub mod stub;
pub mod usage;

pub use call::{
    JudgeAnswer, JudgeSource, SpendCheck, SystemOneAsk, call_judge, call_judge_once_with_ask,
    call_judge_with, call_role, judge_source,
};
pub use config::{ConfigError, ModelsConfig};
pub use defaults::{DEFAULT_MODELS, JEV};
pub use gateway::GatewayProvider;
pub use harness::{Harness, harness_dispatch};
pub use judge_endpoint::JudgeProvider;
pub use key::ApiKey;
pub use provider::{ModelReply, ModelRequest, Provider, ProviderError, ScriptedProvider, Usage};
pub use resolve::{
    Resolution, WORK_ROLES, resolve, resolve_approver, resolve_for_run, resolve_reviewer,
    resolve_second_opinion,
};
pub use role::{ModelId, Role, Strength};
pub use route::{Dispatch, Route, route};
pub use spend::{SpendSummary, Totals, record, summary};
pub use usage::{DispatchRecord, UsageLog, UsageRecord};
