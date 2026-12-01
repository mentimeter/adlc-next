use crate::{
    Mode,
    git::{self, HISTORY_NEXT, error},
};
use adlc_evidence::{Error, Settings, signing_settings};
use adlc_signals::RepoRules;
use serde_json::Value;
use std::path::{Component, Path};

pub struct BasePolicy {
    pub allow_eval: bool,
    pub allow_express: bool,
    pub mode: Mode,
    pub signing: Settings,
    pub rules: RepoRules,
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

pub fn allow_express(value: &Value) -> Result<Option<bool>, Error> {
    gate_boolean(value, "allowExpress")
}
fn parse(bytes: &[u8]) -> Result<Value, Error> {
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
        let mut rules = RepoRules::from_config_json(Some(text)).map_err(|e| {
            error(
                format!("Fix signal rules in the trusted base config: {e}"),
                HISTORY_NEXT,
            )
        })?;
        let mut selected = mode(&config)?.or(requested).unwrap_or(Mode::Warn);
        let mut eval = gate_boolean(&config, "allowEval")?.unwrap_or(false);
        let mut express = allow_express(&config)?.unwrap_or(false);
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
            eval = gate_boolean(&org, "allowEval")?.unwrap_or(eval);
            express = allow_express(&org)?.unwrap_or(express);
            if org.get("signing").is_some() {
                signing = signing_settings(&org.to_string())?;
            }
            // A run reads the floor of humanGates only from .adlc/config.json; so does the gate.
            rules = rules.union(
                RepoRules::from_config_json(Some(&org.to_string()))
                    .map_err(|e| {
                        error(
                            format!("Fix signal rules in the trusted base policy: {e}"),
                            HISTORY_NEXT,
                        )
                    })?
                    .without_human_gates(),
            );
        }
        Ok(Self {
            allow_eval: eval,
            allow_express: express,
            mode: selected,
            signing,
            rules,
        })
    }
}
