//! Add-only signals from requests, plans and repository changes.
pub mod conformance;
mod diff;
pub mod judge;
mod rules;
pub mod steps;
pub use adlc_paths::config::ConfigError;
pub use diff::diff_between;
pub use diff::read_diff;
pub use rules::{
    config_unavailable, diff_rules, ignored, plan_rules, planner_signals, request_rules,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignalId {
    BehaviorChange,
    SensitiveCode,
    TrustRootChange,
    UnclearRequest,
}
impl SignalId {
    pub const ALL: [Self; 4] = [
        Self::BehaviorChange,
        Self::SensitiveCode,
        Self::TrustRootChange,
        Self::UnclearRequest,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BehaviorChange => "behavior-change",
            Self::SensitiveCode => "sensitive-code",
            Self::TrustRootChange => "trust-root-change",
            Self::UnclearRequest => "unclear-request",
        }
    }
    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == id)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Request,
    Diff,
    RepoConfig,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    pub id: SignalId,
    pub from: Source,
    pub reason: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SignalSet(Vec<Signal>);
impl SignalSet {
    pub fn merge(&mut self, signals: impl IntoIterator<Item = Signal>) -> Vec<SignalId> {
        let mut added = Vec::new();
        for signal in signals {
            if !self.contains(signal.id) {
                added.push(signal.id);
                self.0.push(signal);
            }
        }
        self.0.sort_by_key(|s| s.id);
        added
    }
    pub fn contains(&self, id: SignalId) -> bool {
        self.0.iter().any(|s| s.id == id)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Signal> {
        self.0.iter()
    }
    pub fn ids(&self) -> Vec<String> {
        self.0.iter().map(|s| s.id.as_str().into()).collect()
    }
}
#[derive(Debug, Clone, Default)]
pub struct RepoRules {
    pub sensitive: Vec<String>,
    pub trust_root: Vec<String>,
}
impl RepoRules {
    pub fn from_config_json(text: Option<&str>) -> Result<Self, ConfigError> {
        if let Some(text) = text {
            let value: serde_json::Value = serde_json::from_str(text).map_err(|e| ConfigError {
                message: format!("Fix .adlc/config.json: {e}"),
            })?;
            if !value.is_object() {
                return Err(ConfigError {
                    message: "Make .adlc/config.json an object.".into(),
                });
            }
            if let Some(signals) = value.get("signals") {
                let object = signals.as_object().ok_or_else(|| ConfigError {
                    message: "Make signals in .adlc/config.json an object.".into(),
                })?;
                for (id, rule) in object {
                    if !["sensitive-code", "trust-root-change"].contains(&id.as_str())
                        || !rule
                            .as_object()
                            .is_some_and(|o| o.keys().all(|k| k == "paths"))
                    {
                        let message = "Use only paths for sensitive-code and trust-root-change in .adlc/config.json.";
                        return Err(ConfigError {
                            message: message.into(),
                        });
                    }
                }
            }
        }
        Ok(Self {
            sensitive: adlc_paths::config::patterns_at(
                text,
                &["signals", "sensitive-code", "paths"],
            )?,
            trust_root: adlc_paths::config::patterns_at(
                text,
                &["signals", "trust-root-change", "paths"],
            )?,
        })
    }
    pub fn union(mut self, other: Self) -> Self {
        self.sensitive.extend(other.sensitive);
        self.trust_root.extend(other.trust_root);
        self
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Added,
    Modified,
    Deleted,
    Renamed { from: String },
    ModeOnly,
}
impl Status {
    pub fn renamed_from(&self) -> Option<&str> {
        match self {
            Self::Renamed { from } => Some(from),
            _ => None,
        }
    }
}
#[derive(Debug, Clone)]
pub struct FileChange {
    pub path: String,
    pub status: Status,
    pub old: Option<String>,
    pub new: Option<String>,
    pub binary: bool,
    pub mode_changed: bool,
}
#[derive(Debug, Clone, Default)]
pub struct Diff {
    pub files: Vec<FileChange>,
}
#[derive(Debug, Clone)]
pub struct Undecided {
    pub id: SignalId,
    pub question: &'static str,
    pub files: Vec<String>,
}
#[derive(Debug, Clone, Default)]
pub struct RuleOutcome {
    pub raised: Vec<Signal>,
    pub undecided: Vec<Undecided>,
}
