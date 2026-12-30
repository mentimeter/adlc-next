//! Add-only signals from requests, plans and repository changes.
mod config_only;
#[cfg(test)]
mod config_only_git_tests;
#[cfg(test)]
mod config_only_tests;
pub mod config_request;
pub mod conformance;
mod diff;
pub mod gates;
pub mod grants;
pub mod judge;
mod living;
pub mod practice;
pub use practice::{PracticeJudgment, PracticeQuestion, PracticeSignal, is_practice_id};
pub mod remote;
pub mod retract;
pub mod reviewers;
mod rules;
pub use living::{living_spec, living_spec_entry};
pub use rules::{floor as in_fixed_floor, is_codeowners, protected_path, trust_root_names};
pub mod steps;
pub mod team_rules;
pub use adlc_paths::config::ConfigError;
pub use config_only::{config_only_between, config_only_diff};
pub use diff::drop_baseline_exempt;
pub use diff::read_diff;
pub use diff::{DiffSnapshot, PlainSnapshot, read_diff_snapshot};
pub use diff::{UNREADABLE_PREFIX_BYTES, mostly_unreadable};
pub use diff::{
    WorkingFileError, diff_between, diff_between_matching, diff_between_renames,
    diff_between_renames_matching, diff_between_trees_renames, generated_or_vendored,
    generated_paths, manifests, mark_generated,
};
pub use rules::class_only::class_only;
pub use rules::non_production::{non_production, test_support};
pub use rules::{Removed, RemovedName, code_file, definitions, removed, test_like};
pub use rules::{
    ScopeFacts, WideCounts, config_unavailable, data_file, dependency_only, diff_rules,
    done_when_list, ignored, in_scope_text, legacy_wide_change, manifest_dirs, paths_raising,
    plan_rules, planner_signals, production_path, request_paths, request_rules, request_scan_paths,
    retroactive_instruction_paths, scope_files, scope_path_signals, scope_path_signals_except,
    scope_paths, spec_path_signals, spec_path_signals_except, spec_scan_paths, wide_change,
    wide_counts, wide_signals, without_judge,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignalId {
    BehaviorChange,
    SensitiveCode,
    TrustRootChange,
    InstructionChange,
    TeamRuleChange,
    OwnershipChange,
    UnclearRequest,
    OwnerDecision,
    Retroactive,
    ExistingTestChange,
    OutsideDependency,
    DependencyChange,
    WideChange,
    WideChangeDeep,
    LintIgnore,
    TestLintIgnore,
    GatePolicyChange,
    Removal,
    TestSetupChange,
}
impl SignalId {
    pub const ALL: [Self; 19] = [
        Self::BehaviorChange,
        Self::SensitiveCode,
        Self::TrustRootChange,
        Self::InstructionChange,
        Self::TeamRuleChange,
        Self::OwnershipChange,
        Self::UnclearRequest,
        Self::OwnerDecision,
        Self::Retroactive,
        Self::ExistingTestChange,
        Self::OutsideDependency,
        Self::DependencyChange,
        Self::WideChange,
        Self::WideChangeDeep,
        Self::LintIgnore,
        Self::TestLintIgnore,
        Self::GatePolicyChange,
        Self::Removal,
        Self::TestSetupChange,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BehaviorChange => "behavior-change",
            Self::SensitiveCode => "sensitive-code",
            Self::TrustRootChange => "trust-root-change",
            Self::InstructionChange => "instruction-change",
            Self::TeamRuleChange => "team-rule-change",
            Self::OwnershipChange => "ownership-change",
            Self::UnclearRequest => "unclear-request",
            Self::OwnerDecision => "owner-decision",
            Self::Retroactive => "retroactive",
            Self::ExistingTestChange => "existing-test-change",
            Self::OutsideDependency => "outside-dependency",
            Self::DependencyChange => "dependency-change",
            Self::WideChange => "wide-change",
            Self::WideChangeDeep => "wide-change-deep",
            Self::LintIgnore => "lint-ignore",
            Self::TestLintIgnore => "test-lint-ignore",
            Self::GatePolicyChange => "gate-policy-change",
            Self::Removal => "removal",
            Self::TestSetupChange => "test-setup-change",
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
    Ci,
    Chain,
    Branch,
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
pub struct SignalSet(Vec<RecordedSignal>);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum RecordedSignal {
    Known(Signal),
    Practice(PracticeSignal),
    Unknown(UnknownSignal),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UnknownSignal {
    id: String,
    from: Source,
    reason: String,
}

impl RecordedSignal {
    fn id(&self) -> &str {
        match self {
            Self::Known(signal) => signal.id.as_str(),
            Self::Practice(signal) => &signal.id,
            Self::Unknown(signal) => &signal.id,
        }
    }
}

impl SignalSet {
    pub fn merge(&mut self, signals: impl IntoIterator<Item = Signal>) -> Vec<SignalId> {
        let mut added = Vec::new();
        for signal in signals {
            if let Some(existing) = self.0.iter_mut().find(|s| s.id() == signal.id.as_str()) {
                // Chain provenance is a fallback, not the signal's original source.
                if signal.from != Source::Chain
                    && matches!(existing, RecordedSignal::Known(s) if s.from == Source::Chain)
                {
                    *existing = RecordedSignal::Known(signal);
                }
            } else {
                added.push(signal.id);
                self.0.push(RecordedSignal::Known(signal));
            }
        }
        self.sort();
        added
    }

    /// Adds practice signals. Returns the ids that were new. Like `merge`, a real source
    /// replaces a `Chain` source.
    pub fn merge_practice(
        &mut self,
        signals: impl IntoIterator<Item = PracticeSignal>,
    ) -> Vec<String> {
        let mut added = Vec::new();
        for signal in signals {
            if let Some(existing) = self.0.iter_mut().find(|s| s.id() == signal.id) {
                if signal.from != Source::Chain
                    && matches!(existing, RecordedSignal::Practice(s) if s.from == Source::Chain)
                {
                    *existing = RecordedSignal::Practice(signal);
                } else if signal.from != Source::Chain
                    && let RecordedSignal::Practice(have) = existing
                {
                    // Each scan of the run adds its part to the reason (contract §5, "Practice
                    // signals"), so "Raised by" names the paths of every scan.
                    have.reason = practice::combine_reasons(&have.reason, &signal.reason);
                }
            } else {
                added.push(signal.id.clone());
                self.0.push(RecordedSignal::Practice(signal));
            }
        }
        self.sort();
        added
    }

    /// The practice signals of the run (contract §5, "Practice signals").
    pub fn practices(&self) -> impl Iterator<Item = &PracticeSignal> {
        self.0.iter().filter_map(|s| match s {
            RecordedSignal::Practice(signal) => Some(signal),
            _ => None,
        })
    }

    pub fn contains_practice(&self, id: &str) -> bool {
        self.practices().any(|signal| signal.id == id)
    }

    /// Unknown ids stay in the certificate but cannot switch on steps.
    pub fn merge_chain(&mut self, ids: impl IntoIterator<Item = String>) {
        for id in ids {
            if self.0.iter().any(|signal| signal.id() == id) {
                continue;
            }
            let from = Source::Chain;
            let reason = "kept from the statement chain".into();
            self.0.push(match SignalId::parse(&id) {
                Some(id) => RecordedSignal::Known(Signal { id, from, reason }),
                None => match PracticeSignal::new(&id, from, reason.clone()) {
                    Some(signal) => RecordedSignal::Practice(signal),
                    None => RecordedSignal::Unknown(UnknownSignal { id, from, reason }),
                },
            });
        }
        self.sort();
    }

    fn sort(&mut self) {
        self.0.sort_by(|a, b| a.id().cmp(b.id()));
    }

    /// Removes a known signal. A planner retraction (`retract::retract`) and [`Self::without`]
    /// call this.
    pub(crate) fn remove(&mut self, id: SignalId) {
        self.0.retain(|signal| signal.id() != id.as_str());
    }

    pub fn contains(&self, id: SignalId) -> bool {
        self.iter().any(|s| s.id == id)
    }
    /// A copy without the known signal `id`, to derive a level that a rule lets the signal
    /// skip. The run keeps the signal itself.
    pub fn without(&self, id: SignalId) -> Self {
        let mut copy = self.clone();
        copy.remove(id);
        copy
    }
    /// Only known signals participate in step derivation and explanations.
    pub fn iter(&self) -> impl Iterator<Item = &Signal> {
        self.0.iter().filter_map(|s| match s {
            RecordedSignal::Known(signal) => Some(signal),
            RecordedSignal::Practice(_) | RecordedSignal::Unknown(_) => None,
        })
    }
    pub fn ids(&self) -> Vec<String> {
        self.0.iter().map(|s| s.id().into()).collect()
    }
}
/// The built-in `signals.scope-scan.files` cap (contract §5, "Rules for the scope scan").
pub const SCOPE_FILES: u64 = 200;
const SCOPE_FILES_MAX: u64 = 100_000;
#[derive(Debug, Clone, Default)]
pub struct RepoRules {
    pub sensitive: Vec<String>,
    pub trust_root: Vec<String>,
    /// Lower `wide-change` limits; a repository can only lower the built-in ones.
    pub wide_lines: Option<u64>,
    pub wide_files: Option<u64>,
    pub wide_modules: Option<u64>,
    /// The `signals.scope-scan.files` cap: the most tracked files that one folder or glob
    /// entry of the plan's `scope` may match and still be scanned (contract §5).
    pub scope_files: Option<u64>,
    /// Whether a `humanGates` section turns the fixed floor on (contract §12).
    pub human_gates: bool,
    /// The `humanGates.floorPaths` globs.
    pub floor: Vec<String>,
    /// The file that `policy` names, as written. It counts only with `human_gates`.
    pub policy: Vec<String>,
    /// The `signals.behavior-change.nonProduction` globs, one list for each config read. A path
    /// that every list matches raises no `behavior-change`. An empty list matches nothing, so a
    /// branch config can narrow the base list but never widen it.
    pub non_production: Vec<Vec<String>>,
    /// The `signals.behavior-change.judgePaths` globs, one list for each config read. The judge
    /// decides a code edit to a path that every list matches.
    pub judge_paths: Vec<Vec<String>>,
    /// The `signals.behavior-change.translations` globs, one list for each config read. A path
    /// that every list matches is a translation file, besides the built-in locale layouts.
    pub translations: Vec<Vec<String>>,
    /// The `files.paths` and `files.registries` globs of the practices of the external packs,
    /// one list for each read of the packs. A path that every list matches is a verification
    /// file: it raises no `behavior-change`, mutation skips it and wide-change does not count
    /// it as production code. A config never holds this list. ADLC reads it from the packs
    /// of the run base, so a branch can narrow the proof files of its base but never widen them.
    pub verification: Vec<Vec<String>>,
    /// The `signals.levels.floors` entries: a path that one of them matches gets at least its
    /// level (contract §5, "Level floors"). A floor only raises a level. ADLC and the gate
    /// read them only from the config of the run base.
    pub floors: Vec<LevelFloor>,
    /// The `signals.levels.limits` values (contract §5, "Level limits"). A union keeps the
    /// limits of its first config only: ADLC and the gate read them from the run base.
    pub limits: LevelLimits,
    /// The `signals.levels.ceilings` entries (contract §5, "Level ceilings"). A union keeps the
    /// ceilings of its first config only: ADLC and the gate read them from the run base.
    pub ceilings: Vec<LevelFloor>,
    /// The `signals.levels.cap` of the organisation policy: the loosest limits that any
    /// repository may use, and whether ceilings apply (contract §12, "Organisation cap"). A
    /// union keeps the tighter value of each part and applies it to the limits and ceilings.
    pub cap: LevelCap,
}
/// The most `signals.levels.floors` entries that a config may hold.
const FLOORS_MAX: usize = 50;
/// The fixed bounds of `signals.levels.limits` (contract §5, "Level limits"): the loosest value
/// that a repository may set. Each is at most three times its built-in limit, and the
/// `wide-change` bounds stay below the `wide-change-deep` limits of 2000 lines and 40 files.
pub const LIGHT_LINES_BOUND: u64 = 150;
pub const WIDE_LINES_BOUND: u64 = 1_000;
pub const WIDE_FILES_BOUND: u64 = 30;
pub const WIDE_MODULES_BOUND: u64 = 5;
/// The `signals.levels.limits` of a config: the `light` line limit and the `wide-change`
/// limits. Each may be above or below its built-in value, up to its fixed bound.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LevelLimits {
    pub light_lines: Option<u64>,
    pub wide_lines: Option<u64>,
    pub wide_files: Option<u64>,
    pub wide_modules: Option<u64>,
}
/// The `signals.levels.cap` of an organisation policy (contract §12, "Organisation cap"). Each
/// limit is the highest value that a repository's `signals.levels.limits` may take. A cap below
/// the built-in limit allows no loosening, and it never tightens the built-in limit.
/// `ceilings: false` turns every level ceiling off. A part that the cap does not set bounds
/// nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LevelCap {
    pub limits: LevelLimits,
    pub ceilings: Option<bool>,
}
impl LevelCap {
    /// The cap that allows no loosening: every limit at its built-in value, and no ceiling.
    /// ADLC uses it when it cannot read the organisation policy, so it fails closed.
    pub fn closed() -> Self {
        Self {
            limits: LevelLimits {
                light_lines: Some(steps::BOUNDED_MAX_LINES),
                wide_lines: Some(rules::wide::LINES),
                wide_files: Some(rules::wide::FILES),
                wide_modules: Some(rules::wide::MODULES),
            },
            ceilings: Some(false),
        }
    }
    /// The tighter value of each part of two caps.
    fn tighter(self, other: Self) -> Self {
        let lower = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Self {
            limits: LevelLimits {
                light_lines: lower(self.limits.light_lines, other.limits.light_lines),
                wide_lines: lower(self.limits.wide_lines, other.limits.wide_lines),
                wide_files: lower(self.limits.wide_files, other.limits.wide_files),
                wide_modules: lower(self.limits.wide_modules, other.limits.wide_modules),
            },
            ceilings: match (self.ceilings, other.ceilings) {
                (Some(a), Some(b)) => Some(a && b),
                (a, b) => a.or(b),
            },
        }
    }
}
fn level_cap(value: Option<&serde_json::Value>) -> Result<LevelCap, ConfigError> {
    let invalid = || ConfigError {
        message: format!(
            "Use only light (with lines), wide-change (with lines, files and modules) and ceilings (true or false) in signals.levels.cap of the organisation policy. Each limit is an integer from 1 to its bound: light.lines {LIGHT_LINES_BOUND}, wide-change.lines {WIDE_LINES_BOUND}, files {WIDE_FILES_BOUND}, modules {WIDE_MODULES_BOUND}."
        ),
    };
    let Some(cap) = value.and_then(|value| value.get("signals")?.get("levels")?.get("cap")) else {
        return Ok(LevelCap::default());
    };
    let mut cap = cap.as_object().ok_or_else(invalid)?.clone();
    let ceilings = match cap.remove("ceilings") {
        None => None,
        Some(value) => Some(value.as_bool().ok_or_else(invalid)?),
    };
    let limits = limit_values(&cap).ok_or_else(invalid)?;
    Ok(LevelCap { limits, ceilings })
}
fn level_limits(value: Option<&serde_json::Value>) -> Result<LevelLimits, ConfigError> {
    let invalid = || ConfigError {
        message: format!(
            "Use only light (with lines) and wide-change (with lines, files and modules) in signals.levels.limits in .adlc/config.json. Each is an integer from 1 to its bound: light.lines {LIGHT_LINES_BOUND}, wide-change.lines {WIDE_LINES_BOUND}, files {WIDE_FILES_BOUND}, modules {WIDE_MODULES_BOUND}."
        ),
    };
    let Some(limits) = value.and_then(|value| value.get("signals")?.get("levels")?.get("limits"))
    else {
        return Ok(LevelLimits::default());
    };
    limit_values(limits.as_object().ok_or_else(invalid)?).ok_or_else(invalid)
}
/// The `light` and `wide-change` values of a `limits` or `cap` object. `None` for an unknown
/// key or a value outside 1 to its fixed bound.
fn limit_values(limits: &serde_json::Map<String, serde_json::Value>) -> Option<LevelLimits> {
    let mut out = LevelLimits::default();
    for (group, values) in limits {
        let keys: &[(&str, u64)] = match group.as_str() {
            "light" => &[("lines", LIGHT_LINES_BOUND)],
            "wide-change" => &[
                ("lines", WIDE_LINES_BOUND),
                ("files", WIDE_FILES_BOUND),
                ("modules", WIDE_MODULES_BOUND),
            ],
            _ => return None,
        };
        let values = values.as_object()?;
        for (key, value) in values {
            let bound = keys
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, bound)| *bound)?;
            let n = value.as_u64().filter(|n| (1..=bound).contains(n))?;
            match (group.as_str(), key.as_str()) {
                ("light", _) => out.light_lines = Some(n),
                (_, "lines") => out.wide_lines = Some(n),
                (_, "files") => out.wide_files = Some(n),
                _ => out.wide_modules = Some(n),
            }
        }
    }
    Some(out)
}
/// One `signals.levels.floors` or `signals.levels.ceilings` entry: the globs, and the least or
/// the most level of a path that they match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelFloor {
    pub paths: Vec<String>,
    pub level: String,
}
/// The kind of repository rule that set a run's level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleKind {
    /// A `signals.levels.floors` entry raised the level.
    #[default]
    Floor,
    /// A `signals.levels.limits` value above its built-in value kept the level lower.
    Limit,
    /// A `signals.levels.ceilings` entry kept the level at most `light`.
    Ceiling,
}
impl RuleKind {
    fn is_floor(&self) -> bool {
        *self == Self::Floor
    }
}
/// The repository rule that set a run's level: the glob of a floor, or the limit, such as
/// `levels.limits.light.lines: 100`, and the level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelRule {
    pub glob: String,
    pub level: String,
    #[serde(default, skip_serializing_if = "RuleKind::is_floor")]
    pub kind: RuleKind,
}
impl LevelRule {
    /// The level with the rule that set it, such as ``deep (repo rule: `db/migrations/**`)``.
    pub fn label(&self) -> String {
        format!("{} (repo rule: `{}`)", self.level, self.glob)
    }
}
/// The `signals.levels.<key>` entries of a config: `floors` or `ceilings`. Each entry's level is
/// one of `allowed`.
fn level_entries(
    value: Option<&serde_json::Value>,
    key: &str,
    allowed: &[&str],
) -> Result<Vec<LevelFloor>, ConfigError> {
    let message = format!(
        "Use only floors, ceilings, limits and cap in signals.levels in .adlc/config.json. Make {key} a list of at most 50 objects, each with only paths (a nonempty list of path globs without a backtick) and level ({}).",
        allowed.join(", ")
    );
    let invalid = || ConfigError {
        message: message.clone(),
    };
    let Some(levels) = value.and_then(|value| value.get("signals")?.get("levels")) else {
        return Ok(vec![]);
    };
    let levels = levels.as_object().ok_or_else(invalid)?;
    if levels
        .keys()
        .any(|key| !matches!(key.as_str(), "floors" | "ceilings" | "limits" | "cap"))
    {
        return Err(invalid());
    }
    let Some(floors) = levels.get(key) else {
        return Ok(vec![]);
    };
    let floors = floors.as_array().ok_or_else(invalid)?;
    if floors.len() > FLOORS_MAX {
        return Err(invalid());
    }
    floors
        .iter()
        .map(|floor| {
            let object = floor.as_object().ok_or_else(invalid)?;
            if object.keys().any(|key| key != "paths" && key != "level") {
                return Err(invalid());
            }
            let level = object
                .get("level")
                .and_then(serde_json::Value::as_str)
                .filter(|level| allowed.contains(level))
                .ok_or_else(invalid)?;
            let paths = object
                .get("paths")
                .and_then(serde_json::Value::as_array)
                .filter(|paths| !paths.is_empty())
                .ok_or_else(invalid)?
                .iter()
                .map(|path| {
                    let path = path.as_str().filter(|path| !path.contains('`'));
                    let path = path.ok_or_else(invalid)?;
                    adlc_paths::config::relative_pattern(path)?;
                    Ok(path.to_owned())
                })
                .collect::<Result<Vec<_>, ConfigError>>()?;
            Ok(LevelFloor {
                paths,
                level: level.into(),
            })
        })
        .collect()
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
                    if id == "wide-change" {
                        let valid = rule.as_object().is_some_and(|o| {
                            o.iter().all(|(k, v)| {
                                ["lines", "files", "modules"].contains(&k.as_str())
                                    && v.as_u64().is_some_and(|n| (1..=100_000).contains(&n))
                            })
                        });
                        if !valid {
                            return Err(ConfigError {
                                message: "Use only lines, files and modules, each an integer from 1 to 100000, for signals.wide-change in .adlc/config.json.".into(),
                            });
                        }
                        continue;
                    }
                    if id == "scope-scan" {
                        let valid = rule.as_object().is_some_and(|o| {
                            o.iter().all(|(k, v)| {
                                k == "files" && v.as_u64().is_some_and(|n| n <= SCOPE_FILES_MAX)
                            })
                        });
                        if !valid {
                            return Err(ConfigError {
                                message: "Use only files, an integer from 0 to 100000, for signals.scope-scan in .adlc/config.json.".into(),
                            });
                        }
                        continue;
                    }
                    if id == "levels" {
                        continue;
                    }
                    if id == "behavior-change" {
                        let valid = rule.as_object().is_some_and(|o| {
                            o.keys().all(|k| {
                                ["nonProduction", "judgePaths", "translations"]
                                    .contains(&k.as_str())
                            })
                        });
                        if !valid {
                            return Err(ConfigError {
                                message: "Use only nonProduction, judgePaths and translations, each a list of path globs, for signals.behavior-change in .adlc/config.json.".into(),
                            });
                        }
                        continue;
                    }
                    if !["sensitive-code", "trust-root-change"].contains(&id.as_str())
                        || !rule
                            .as_object()
                            .is_some_and(|o| o.keys().all(|k| k == "paths"))
                    {
                        let message = "Use only paths for sensitive-code and trust-root-change, lines, files and modules for wide-change, files for scope-scan, and floors and limits for levels, in .adlc/config.json.";
                        return Err(ConfigError {
                            message: message.into(),
                        });
                    }
                }
            }
        }
        let wide = |key: &str| {
            text.and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|value| value["signals"]["wide-change"][key].as_u64())
        };
        let value = text.and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
        let gates = value
            .as_ref()
            .map(gates::HumanGates::from_config)
            .transpose()?
            .flatten();
        let policy = value
            .as_ref()
            .and_then(|value| value.get("policy")?.as_str())
            .filter(|path| adlc_paths::config::relative_pattern(path).is_ok())
            .map(String::from);
        let rules = Self {
            floors: level_entries(value.as_ref(), "floors", &["light", "full", "deep"])?,
            ceilings: level_entries(value.as_ref(), "ceilings", &["light"])?,
            limits: level_limits(value.as_ref())?,
            cap: level_cap(value.as_ref())?,
            non_production: vec![adlc_paths::config::patterns_at(
                text,
                &["signals", "behavior-change", "nonProduction"],
            )?],
            judge_paths: vec![adlc_paths::config::patterns_at(
                text,
                &["signals", "behavior-change", "judgePaths"],
            )?],
            translations: vec![adlc_paths::config::patterns_at(
                text,
                &["signals", "behavior-change", "translations"],
            )?],
            verification: Vec::new(),
            human_gates: gates.is_some(),
            floor: gates.map(|gates| gates.floor_paths).unwrap_or_default(),
            policy: policy.into_iter().collect(),
            wide_lines: wide("lines"),
            wide_files: wide("files"),
            wide_modules: wide("modules"),
            scope_files: value
                .as_ref()
                .and_then(|value| value["signals"]["scope-scan"]["files"].as_u64()),
            sensitive: adlc_paths::config::patterns_at(
                text,
                &["signals", "sensitive-code", "paths"],
            )?,
            trust_root: adlc_paths::config::patterns_at(
                text,
                &["signals", "trust-root-change", "paths"],
            )?,
        };
        let cap = rules.cap;
        Ok(rules.capped(cap))
    }
    /// The rules with `cap` applied: each limit at most the cap's value, but never below its
    /// built-in value, and no ceiling when the cap turns them off (contract §12, "Organisation
    /// cap"). The cap only takes loosening away.
    pub fn capped(mut self, cap: LevelCap) -> Self {
        let clamp = |limit: Option<u64>, cap: Option<u64>, built_in: u64| match (limit, cap) {
            (Some(limit), Some(cap)) => Some(limit.min(cap.max(built_in))),
            (limit, _) => limit,
        };
        self.limits = LevelLimits {
            light_lines: clamp(
                self.limits.light_lines,
                cap.limits.light_lines,
                steps::BOUNDED_MAX_LINES,
            ),
            wide_lines: clamp(
                self.limits.wide_lines,
                cap.limits.wide_lines,
                rules::wide::LINES,
            ),
            wide_files: clamp(
                self.limits.wide_files,
                cap.limits.wide_files,
                rules::wide::FILES,
            ),
            wide_modules: clamp(
                self.limits.wide_modules,
                cap.limits.wide_modules,
                rules::wide::MODULES,
            ),
        };
        if cap.ceilings == Some(false) {
            self.ceilings.clear();
        }
        self.cap = self.cap.tighter(cap);
        self
    }
    /// The scope-scan cap that applies: the lowest configured value, or the built-in one.
    pub fn scope_files_cap(&self) -> u64 {
        self.scope_files.unwrap_or(SCOPE_FILES)
    }
    pub fn union(mut self, other: Self) -> Self {
        self.sensitive.extend(other.sensitive);
        self.trust_root.extend(other.trust_root);
        let lower = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.wide_lines = lower(self.wide_lines, other.wide_lines);
        self.wide_files = lower(self.wide_files, other.wide_files);
        self.wide_modules = lower(self.wide_modules, other.wide_modules);
        self.scope_files = lower(self.scope_files, other.scope_files);
        self.human_gates |= other.human_gates;
        self.floor.extend(other.floor);
        self.policy.extend(other.policy);
        self.non_production.extend(other.non_production);
        self.judge_paths.extend(other.judge_paths);
        self.translations.extend(other.translations);
        self.verification.extend(other.verification);
        self.floors.extend(other.floors);
        // The limits and ceilings of `other` never apply: the first config of a union is the
        // run base's, and only its limits and ceilings count (contract §5, "Level limits" and
        // "Level ceilings"). Its cap does: a cap only takes loosening away.
        self.capped(other.cap)
    }
    /// The rules without the `signals.levels` limits. The gate reads them only from the run
    /// base's `.adlc/config.json`, so an organisation policy sets none.
    pub fn without_level_limits(mut self) -> Self {
        self.limits = LevelLimits::default();
        self
    }
    /// The rules without the `signals.levels` ceilings. The gate reads them only from the run
    /// base's `.adlc/config.json`, so an organisation policy sets none.
    pub fn without_level_ceilings(mut self) -> Self {
        self.ceilings.clear();
        self
    }
    /// The ceiling that `paths` get: `Some` when every path matches a ceiling and no path is a
    /// trust root or another protected path. The rule names the first glob that matched. A
    /// path under `.adlc/changes/` is run data and counts for nothing (contract §5, "Level
    /// ceilings").
    pub fn level_ceiling<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Option<LevelRule> {
        if self.ceilings.is_empty() {
            return None;
        }
        let mut first: Option<&String> = None;
        for path in paths
            .into_iter()
            .map(|path| path.trim_start_matches("./"))
            .filter(|path| !rules::under_run_folder(path))
        {
            if rules::protected_path(path, self) {
                return None;
            }
            let glob = self
                .ceilings
                .iter()
                .flat_map(|ceiling| &ceiling.paths)
                .find(|glob| adlc_paths::glob::matches(glob, path))?;
            first.get_or_insert(glob);
        }
        Some(LevelRule {
            glob: first?.clone(),
            level: "light".into(),
            kind: RuleKind::Ceiling,
        })
    }
    /// The `light` line limit: the repository's `signals.levels.limits.light.lines`, or the
    /// built-in [`steps::BOUNDED_MAX_LINES`].
    pub fn light_lines(&self) -> u64 {
        self.limits.light_lines.unwrap_or(steps::BOUNDED_MAX_LINES)
    }
    /// The `wide-change` limits that apply, as lines, files and modules: the lowest
    /// `signals.wide-change` value, else the repository's `signals.levels.limits.wide-change`
    /// value, else the built-in limit.
    pub fn wide_limits(&self) -> (u64, u64, u64) {
        let limit = |set: Option<u64>, repo: Option<u64>, built_in: u64| {
            let base = repo.unwrap_or(built_in);
            set.map_or(base, |n| n.min(base))
        };
        (
            limit(self.wide_lines, self.limits.wide_lines, rules::wide::LINES),
            limit(self.wide_files, self.limits.wide_files, rules::wide::FILES),
            limit(
                self.wide_modules,
                self.limits.wide_modules,
                rules::wide::MODULES,
            ),
        )
    }
    /// The first repository limit above its built-in value that a diff with `counts` needs to
    /// stay at its level, such as `levels.limits.light.lines: 100`. `light` says whether the run
    /// is `light`, so that its line limit counts. `None` when the built-in limits give the same
    /// result (contract §5, "Level limits").
    pub fn loosened_limit(&self, counts: &WideCounts, light: bool) -> Option<String> {
        let light_lines = self.light_lines();
        if light && counts.lines > steps::BOUNDED_MAX_LINES && counts.lines <= light_lines {
            return Some(format!("levels.limits.light.lines: {light_lines}"));
        }
        let (lines, files, modules) = self.wide_limits();
        [
            ("lines", Some(counts.lines), rules::wide::LINES, lines),
            ("files", Some(counts.files), rules::wide::FILES, files),
            ("modules", counts.modules, rules::wide::MODULES, modules),
        ]
        .into_iter()
        .find(|(_, count, built_in, limit)| {
            count.is_some_and(|count| count > *built_in && count <= *limit)
        })
        .map(|(key, _, _, limit)| format!("levels.limits.wide-change.{key}: {limit}"))
    }
    /// The rules without the `signals.levels` floors. ADLC and the gate read the floors only
    /// from the run base's `.adlc/config.json`, so a branch or an organisation policy adds none.
    pub fn without_level_floors(mut self) -> Self {
        self.floors.clear();
        self
    }
    /// The highest floor that one of `paths` gets, with the first glob that matched it. A path
    /// under `.adlc/changes/` is run data and gets none (contract §5, "Level floors").
    pub fn level_floor<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Option<LevelRule> {
        let paths: Vec<&str> = paths
            .into_iter()
            .map(|path| path.trim_start_matches("./"))
            .filter(|path| !rules::under_run_folder(path))
            .collect();
        let mut best: Option<LevelRule> = None;
        for floor in &self.floors {
            if best
                .as_ref()
                .is_some_and(|best| steps::size_rank(&best.level) >= steps::size_rank(&floor.level))
            {
                continue;
            }
            if let Some(glob) = floor.paths.iter().find(|glob| {
                paths
                    .iter()
                    .any(|path| adlc_paths::glob::matches(glob, path))
            }) {
                best = Some(LevelRule {
                    glob: glob.clone(),
                    level: floor.level.clone(),
                    kind: RuleKind::Floor,
                });
            }
        }
        best
    }
    /// The rules without the `signals.behavior-change` globs. The gate reads them only from the
    /// repository's config, as a run does, so an organisation policy neither adds nor removes one.
    pub fn without_behavior_paths(mut self) -> Self {
        self.non_production.clear();
        self.judge_paths.clear();
        self.translations.clear();
        self
    }
    /// Whether every config read lists `path` under `signals.behavior-change.nonProduction`
    /// (contract §5, "Paths that change no behavior").
    pub fn is_listed_non_production(&self, path: &str) -> bool {
        every_list_matches(&self.non_production, path)
    }
    /// Whether every read of the packs lists `path` under the `files` of a practice (contract
    /// §5, "Paths that change no behavior").
    pub fn is_verification(&self, path: &str) -> bool {
        every_list_matches(&self.verification, path)
    }
    /// Whether every config read lists `path` under `signals.behavior-change.judgePaths`.
    pub fn is_judge_path(&self, path: &str) -> bool {
        every_list_matches(&self.judge_paths, path)
    }
    /// Whether every config read lists `path` under `signals.behavior-change.translations`.
    pub fn is_listed_translation(&self, path: &str) -> bool {
        every_list_matches(&self.translations, path)
    }
    /// The rules without the `humanGates` floor. The gate reads the floor only from the
    /// repository's config, as a run does, so both compute the same signals.
    pub fn without_human_gates(mut self) -> Self {
        self.human_gates = false;
        self.floor.clear();
        self.policy.clear();
        self
    }
}
fn every_list_matches(lists: &[Vec<String>], path: &str) -> bool {
    !lists.is_empty()
        && lists
            .iter()
            .all(|globs| adlc_paths::glob::any_match(globs, path))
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
    pub symlink_changed: bool,
    /// The old side is a symbolic link, so `old` holds its target.
    pub old_link: bool,
    /// The new side is a symbolic link, so `new` holds its target.
    pub new_link: bool,
    /// The run's base marks the path `linguist-generated`. A `.gitattributes` file never is.
    pub generated: bool,
    /// The bytes on both sides of the change are exactly equal. A pure move needs this.
    pub same_bytes: bool,
}
#[derive(Debug, Clone, Default)]
pub struct Diff {
    pub files: Vec<FileChange>,
    /// The symbolic links in the base tree, as (link path, target) pairs.
    pub base_links: Vec<(String, String)>,
    /// The paths that base `REVIEW.md` files import, directly or not.
    pub base_rule_imports: Vec<String>,
    /// Every path tracked at the base, or `None` when the tree was not read in full.
    pub base_paths: Option<Vec<String>>,
    /// Rename source paths that the run's base marks `linguist-generated`.
    pub generated_rename_sources: std::collections::BTreeSet<String>,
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
