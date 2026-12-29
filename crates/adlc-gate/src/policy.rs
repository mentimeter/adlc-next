use crate::{
    Mode,
    git::{self, HISTORY_NEXT, error},
};
use adlc_evidence::{Error, Settings, signing_settings};
use adlc_pack_model::config::{MutationMode, TestFirstMode};
use adlc_signals::{
    RepoRules,
    gates::{Effective, HumanGates, effective},
};
use serde_json::Value;
use std::path::{Component, Path};

/// Where the trusted base sets the mutation mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MutationModeSource {
    Config,
    Policy,
}

/// The mutation mode that the trusted base config and organisation policy resolve to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BaseMutationMode {
    pub mode: MutationMode,
    pub source: Option<MutationModeSource>,
}

/// What the gate does when a statement comes from a newer adlc-next with data it does
/// not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewerWriter {
    Warn,
    Fail,
}

impl NewerWriter {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "warn" => Some(Self::Warn),
            "fail" => Some(Self::Fail),
            _ => None,
        }
    }
}

/// Whether the trusted base forces test-first on, and where: the base config or the
/// organisation policy sets `testFirst.mode` to `on` (contract §10, "Test-first off").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BaseTestFirst {
    pub forced_on: Option<MutationModeSource>,
    /// The base config or the policy lock sets `testFirst.mode` to `off`.
    pub off: bool,
}

pub struct BasePolicy {
    pub allow_eval: bool,
    pub allow_express: bool,
    /// `gate.botAccounts`: host logins whose dependency-only pull requests need no run
    /// (contract §10, "Bot accounts").
    pub bot_accounts: Vec<String>,
    /// `gate.exemptPaths`: path globs whose pull requests need no run (contract §10,
    /// "Exempt paths").
    pub exempt_paths: Vec<String>,
    /// `gate.requireOfficialBuild`: fail statements whose build is absent or unofficial.
    pub require_official_build: bool,
    /// `gate.minToolVersion`: the oldest tool version the gate accepts.
    pub min_tool_version: Option<String>,
    /// `gate.newerWriter`: warn or fail on a statement from a newer adlc-next.
    pub newer_writer: NewerWriter,
    pub mode: Mode,
    pub signing: Settings,
    /// Whether the trusted base allows delegated run signers: neither the base config nor
    /// the organisation policy sets `signing.delegatedSigners` to `off` (contract §12).
    pub delegated_signers: bool,
    pub rules: RepoRules,
    /// The effective `humanGates` table of the base config and its policy file, when
    /// either holds the section (contract §12).
    pub human_gates: Option<Effective>,
    /// The `test.dataFiles` of the base config: data that freezes with the tests
    /// (contract §6, "Test data files").
    pub test_data: adlc_packs::test_data::TestData,
    /// The `mutation.mode` that the base config and organisation policy resolve to. An invalid
    /// value or policy lock is an error for the gate to report as a finding.
    pub mutation_mode: Result<BaseMutationMode, Error>,
    /// Whether the base config or organisation policy forces `testFirst.mode` on. An invalid
    /// value or policy lock is an error for the gate to report as a finding.
    pub test_first_mode: Result<BaseTestFirst, Error>,
}
fn human_gates(value: &Value, file: &str) -> Result<Option<HumanGates>, Error> {
    HumanGates::from_config(value).map_err(|e| {
        error(
            format!("Fix humanGates in the trusted base {file}: {}", e.message),
            HISTORY_NEXT,
        )
    })
}
fn gate_boolean(value: &Value, key: &str) -> Result<Option<bool>, Error> {
    value
        .get("gate")
        .and_then(|g| g.get(key))
        .map(|v| {
            v.as_bool().ok_or_else(|| {
                error(
                    format!("Set gate.{key} to a boolean in the trusted base config or policy."),
                    HISTORY_NEXT,
                )
            })
        })
        .transpose()
}

fn min_tool_version(value: &Value) -> Result<Option<String>, Error> {
    value
        .get("gate")
        .and_then(|g| g.get("minToolVersion"))
        .map(|v| {
            v.as_str()
                .filter(|version| crate::producer::valid_min_version(version))
                .map(str::to_owned)
                .ok_or_else(|| {
                    error(
                        "Set gate.minToolVersion to a version such as \"0.2.0\" in the trusted base config or policy.",
                        HISTORY_NEXT,
                    )
                })
        })
        .transpose()
}

fn gate_newer_writer(value: &Value) -> Result<Option<NewerWriter>, Error> {
    value
        .get("gate")
        .and_then(|gate| gate.get("newerWriter"))
        .map(|value| {
            value.as_str().and_then(NewerWriter::parse).ok_or_else(|| {
                error(
                    "Set gate.newerWriter to warn or fail in the trusted base config or policy.",
                    HISTORY_NEXT,
                )
            })
        })
        .transpose()
}

/// A GitHub login: letters, digits and hyphens, with an optional `[bot]` suffix.
fn login(text: &str) -> bool {
    let name = text.strip_suffix("[bot]").unwrap_or(text);
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
fn bot_accounts(value: &Value) -> Result<Option<Vec<String>>, Error> {
    let Some(list) = value.get("gate").and_then(|g| g.get("botAccounts")) else {
        return Ok(None);
    };
    let invalid = || {
        error(
            "Set gate.botAccounts to a list of host logins, such as \"dependabot[bot]\", in the trusted base config or policy.",
            HISTORY_NEXT,
        )
    };
    list.as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .filter(|text| login(text))
                .map(str::to_string)
                .ok_or_else(invalid)
        })
        .collect::<Result<_, _>>()
        .map(Some)
}

fn exempt_paths(value: &Value) -> Result<Option<Vec<String>>, Error> {
    let Some(list) = value.get("gate").and_then(|g| g.get("exemptPaths")) else {
        return Ok(None);
    };
    let invalid = || {
        error(
            "Set gate.exemptPaths to a list of relative path globs, such as \"docs/**\", in the trusted base config or policy.",
            HISTORY_NEXT,
        )
    };
    list.as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .filter(|text| adlc_paths::config::relative_pattern(text).is_ok())
                .map(str::to_string)
                .ok_or_else(invalid)
        })
        .collect::<Result<_, _>>()
        .map(Some)
}

pub fn allow_express(value: &Value) -> Result<Option<bool>, Error> {
    gate_boolean(value, "allowExpress")
}
fn parse(bytes: &[u8]) -> Result<Value, Error> {
    if let Some(key) = adlc_ticket::json::duplicate_key(bytes) {
        return Err(error(
            format!("Duplicate `{key}` key in trusted base config or policy; remove all but one."),
            HISTORY_NEXT,
        ));
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|_| {
        error(
            "Cannot parse trusted base config or policy; fix its JSON.",
            HISTORY_NEXT,
        )
    })?;
    if !value.is_object() {
        return Err(error(
            "Trusted base config or policy must be an object.",
            HISTORY_NEXT,
        ));
    }
    Ok(value)
}
fn mode(value: &Value) -> Result<Option<Mode>, Error> {
    let Some(gate) = value.get("gate") else {
        return Ok(None);
    };
    if !gate.is_object() {
        return Err(error(
            "Set gate to an object in the trusted base config.",
            HISTORY_NEXT,
        ));
    }
    gate.get("mode")
        .map(|v| match v.as_str() {
            Some("off") => Ok(Mode::Off),
            Some("warn") => Ok(Mode::Warn),
            Some("enforce") => Ok(Mode::Enforce),
            _ => Err(error(
                "Set gate.mode to off, warn or enforce in the trusted base config.",
                HISTORY_NEXT,
            )),
        })
        .transpose()
}
impl BasePolicy {
    pub fn read(top: &Path, base: &str, requested: Option<Mode>) -> Result<Self, Error> {
        let bytes = git::file(top, base, ".adlc/config.json")?.unwrap_or_else(|| b"{}".to_vec());
        let config = parse(&bytes)?;
        adlc_paths::config::PlanReview::from_config(&config)
            .map_err(|e| error(e.message, HISTORY_NEXT))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| error("Base config must be UTF-8.", HISTORY_NEXT))?;
        let mut signing = signing_settings(text)?;
        let mut delegated = vec![signing.delegated_signers];
        let test_data = adlc_packs::test_data::TestData::from_config(Some(text)).map_err(|e| {
            error(
                format!(
                    "Fix test.dataFiles in the trusted base config: {}",
                    e.message
                ),
                HISTORY_NEXT,
            )
        })?;
        let mut rules = RepoRules::from_config_json(Some(text)).map_err(|e| {
            error(
                format!("Fix signal rules in the trusted base config: {e}"),
                HISTORY_NEXT,
            )
        })?;
        let mut selected = mode(&config)?.or(requested).unwrap_or(Mode::Warn);
        let mut base_mutation = match adlc_packs::config::mutation_mode(&config) {
            Ok(Some(mode)) => Ok(BaseMutationMode {
                mode,
                source: Some(MutationModeSource::Config),
            }),
            Ok(None) => Ok(BaseMutationMode {
                mode: MutationMode::Off,
                source: None,
            }),
            Err(message) => Err(error(
                format!("Fix mutation.mode in the trusted base .adlc/config.json: {message}"),
                "Set mutation.mode to \"off\" or \"on\" in .adlc/config.json at the base branch, then retry verify.",
            )),
        };
        let mut base_test_first = match adlc_packs::config::test_first_mode(&config) {
            Ok(mode) => Ok(BaseTestFirst {
                forced_on: (mode == Some(TestFirstMode::On)).then_some(MutationModeSource::Config),
                off: mode == Some(TestFirstMode::Off),
            }),
            Err(message) => Err(error(
                format!("Fix testFirst.mode in the trusted base .adlc/config.json: {message}"),
                "Set testFirst.mode to \"on\" or \"off\" in .adlc/config.json at the base branch, then retry verify.",
            )),
        };
        let mut eval = gate_boolean(&config, "allowEval")?.unwrap_or(false);
        let mut express = allow_express(&config)?.unwrap_or(false);
        let mut bots = bot_accounts(&config)?.unwrap_or_default();
        let mut exempt = exempt_paths(&config)?.unwrap_or_default();
        let mut require_official = gate_boolean(&config, "requireOfficialBuild")?.unwrap_or(false);
        let mut min_tool = min_tool_version(&config)?;
        let mut newer_writer = gate_newer_writer(&config)?.unwrap_or(NewerWriter::Warn);
        let repository_gates = human_gates(&config, "config")?;
        let mut organisation_gates = None;
        if let Some(policy) = config.get("policy") {
            let path = policy.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                error(
                    "Set policy to a repository-relative data path in the trusted base config.",
                    HISTORY_NEXT,
                )
            })?;
            if path.contains(['\\', ':'])
                || Path::new(path)
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(error(
                    "Policy must name a repository-relative file on the trusted base.",
                    HISTORY_NEXT,
                ));
            }
            let bytes = git::file(top, base, path)?.ok_or_else(|| {
                error(
                    "The trusted base policy is missing; restore it.",
                    HISTORY_NEXT,
                )
            })?;
            let org = parse(&bytes)?;
            selected = mode(&org)?.unwrap_or(selected);
            // A valid policy lock wins over the base config setting, but it never hides an
            // invalid base config setting.
            if base_mutation.is_ok() {
                base_mutation = match org.get("lock") {
                    None => base_mutation,
                    Some(lock) => match lock.as_object() {
                        None => Err(error(
                            format!(
                                "Fix lock in the trusted base policy {path}: lock must be an object."
                            ),
                            "Set lock to an object in the base policy, then retry verify.",
                        )),
                        Some(lock) => match lock.get("mutation.mode") {
                            None => base_mutation,
                            Some(value) => match value.as_str().and_then(MutationMode::parse) {
                                Some(mode) => Ok(BaseMutationMode {
                                    mode,
                                    source: Some(MutationModeSource::Policy),
                                }),
                                None => Err(error(
                                    format!(
                                        "Fix lock[\"mutation.mode\"] in the trusted base policy {path}: {value}. Use \"off\" or \"on\"."
                                    ),
                                    "Set lock[\"mutation.mode\"] to \"off\" or \"on\" in the base policy, then retry verify.",
                                )),
                            },
                        },
                    },
                };
            }
            // As for mutation, a valid lock wins and never hides an invalid base value.
            if base_test_first.is_ok()
                && let Some(lock) = org.get("lock")
                && !lock.is_object()
            {
                base_test_first = Err(error(
                    format!("Fix lock in the trusted base policy {path}: lock must be an object."),
                    "Set lock to an object in the base policy, then retry verify.",
                ));
            }
            if base_test_first.is_ok()
                && let Some(lock) = org.get("lock").and_then(Value::as_object)
                && let Some(value) = lock.get("testFirst.mode")
            {
                base_test_first = match value.as_str().and_then(TestFirstMode::parse) {
                    Some(mode) => Ok(BaseTestFirst {
                        forced_on: (mode == TestFirstMode::On)
                            .then_some(MutationModeSource::Policy),
                        off: mode == TestFirstMode::Off,
                    }),
                    None => Err(error(
                        format!(
                            "Fix lock[\"testFirst.mode\"] in the trusted base policy {path}: {value}. Use \"on\" or \"off\"."
                        ),
                        "Set lock[\"testFirst.mode\"] to \"on\" or \"off\" in the base policy, then retry verify.",
                    )),
                };
            }
            eval = gate_boolean(&org, "allowEval")?.unwrap_or(eval);
            express = allow_express(&org)?.unwrap_or(express);
            bots = bot_accounts(&org)?.unwrap_or(bots);
            exempt = exempt_paths(&org)?.unwrap_or(exempt);
            require_official =
                gate_boolean(&org, "requireOfficialBuild")?.unwrap_or(require_official);
            if let Some(version) = min_tool_version(&org)? {
                min_tool = Some(version);
            }
            if let Some(value) = gate_newer_writer(&org)? {
                newer_writer = value;
            }
            if let Some(lock) = org.get("lock") {
                let lock = lock.as_object().ok_or_else(|| {
                    error(
                        format!(
                            "Fix lock in the trusted base policy {path}: lock must be an object."
                        ),
                        "Set lock to an object in the base policy, then retry verify.",
                    )
                })?;
                if let Some(value) = lock.get("gate.requireOfficialBuild") {
                    require_official = value.as_bool().ok_or_else(|| {
                        error(
                            format!(
                                "Fix lock[\"gate.requireOfficialBuild\"] in the trusted base policy {path}: {value}. Use true or false."
                            ),
                            "Set lock[\"gate.requireOfficialBuild\"] to true or false in the base policy, then retry verify.",
                        )
                    })?;
                }
                if let Some(value) = lock.get("gate.minToolVersion") {
                    min_tool = Some(
                        value
                            .as_str()
                            .filter(|version| crate::producer::valid_min_version(version))
                            .ok_or_else(|| {
                                error(
                                    format!(
                                        "Fix lock[\"gate.minToolVersion\"] in the trusted base policy {path}: {value}. Use a version such as \"0.2.0\"."
                                    ),
                                    "Set lock[\"gate.minToolVersion\"] to a version such as \"0.2.0\" in the base policy, then retry verify.",
                                )
                            })?
                            .to_owned(),
                    );
                }
                if let Some(value) = lock.get("gate.newerWriter") {
                    newer_writer = value
                        .as_str()
                        .and_then(NewerWriter::parse)
                        .ok_or_else(|| {
                            error(
                                format!(
                                    "Fix lock[\"gate.newerWriter\"] in the trusted base policy {path}: {value}. Use \"warn\" or \"fail\"."
                                ),
                                "Set lock[\"gate.newerWriter\"] to \"warn\" or \"fail\" in the base policy, then retry verify.",
                            )
                        })?;
                }
            }
            organisation_gates = human_gates(&org, "policy")?;
            if org.get("signing").is_some() {
                signing = signing_settings(&org.to_string())?;
                delegated.push(signing.delegated_signers);
            }
            // A run reads the floor of humanGates, the behavior-change globs and the level
            // floors, limits and ceilings only from .adlc/config.json; so does the gate.
            rules = rules.union(
                RepoRules::from_config_json(Some(&org.to_string()))
                    .map_err(|e| {
                        error(
                            format!("Fix signal rules in the trusted base policy: {e}"),
                            HISTORY_NEXT,
                        )
                    })?
                    .without_human_gates()
                    .without_behavior_paths()
                    .without_level_floors()
                    .without_level_limits()
                    .without_level_ceilings(),
            );
        }
        // The proof files of the base pack's practices are verification files, as they are in a
        // run (contract §5, "Paths that change no behavior"). A pack that cannot be read gives
        // none, so the proof files stay code.
        rules.verification.push(
            adlc_packs::base_packs::base_choice(top, base)
                .ok()
                .and_then(Result::ok)
                .map(|choice| adlc_packs::practice_rules::proof_globs(&choice.external))
                .unwrap_or_default(),
        );
        Ok(Self {
            allow_eval: eval,
            allow_express: express,
            bot_accounts: bots,
            exempt_paths: exempt,
            require_official_build: require_official,
            min_tool_version: min_tool,
            newer_writer,
            mode: selected,
            // On by default; `off` in the base config or the organisation policy wins.
            delegated_signers: adlc_evidence::delegated_signers_allowed(&delegated),
            signing,
            human_gates: (repository_gates.is_some() || organisation_gates.is_some()).then(|| {
                let mut table = effective(repository_gates.as_ref(), organisation_gates.as_ref());
                // A change to the policy file keeps every decision after the plan with a
                // person, whichever file holds the humanGates section.
                table.policy_files = rules.policy.clone();
                table
            }),
            rules,
            test_data,
            mutation_mode: base_mutation,
            test_first_mode: base_test_first,
        })
    }
}
