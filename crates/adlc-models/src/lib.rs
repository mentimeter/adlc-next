//! Model roles, routing and spend of adlc-next. Every model call goes through the harness, so
//! this crate holds no HTTP code.

pub mod call;
pub mod config;
pub mod defaults;
pub mod harness;
pub mod provider;
pub mod resolve;
pub mod role;
pub mod spend;
pub mod usage;

pub use call::{JudgeAnswer, call_judge, call_role};
pub use config::{ConfigError, ModelsConfig};
pub use defaults::{DEFAULT_MODELS, EARLIER_DEFAULT_MODELS, is_earlier_default};
pub use harness::{Harness, harness_dispatch};
pub use provider::{ModelReply, ModelRequest, Provider, ProviderError, ScriptedProvider, Usage};
pub use resolve::{
    Resolution, WORK_ROLES, resolve, resolve_approver, resolve_fix_reviewer, resolve_for_run,
    resolve_reviewer, resolve_second_opinion, resolve_strength,
};
pub use role::{ModelId, Role, Strength};
pub use spend::{SpendSummary, Totals, record, summary};
pub use usage::{DispatchRecord, UsageLog, UsageRecord};
