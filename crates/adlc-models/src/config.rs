//! The `models` section of `.adlc/config.json`; other sections belong to their crates.

use crate::{ModelId, Role, Strength};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ConfigError {}

fn error(path: &str, fix: &str) -> ConfigError {
    ConfigError(format!(
        ".adlc/config.json: {path}: invalid models settings. Fix the file: {fix}"
    ))
}

#[derive(Debug, Clone)]
pub(crate) enum Choice {
    Strength(Strength),
    Model(ModelId),
}

#[derive(Debug, Clone)]
pub(crate) struct RoleSetting {
    pub choice: Choice,
    pub effort: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ModelsConfig {
    pub(crate) strengths: BTreeMap<Strength, Vec<ModelId>>,
    pub(crate) roles: BTreeMap<String, RoleSetting>,
    pub(crate) effort: BTreeMap<Strength, String>,
}

impl ModelsConfig {
    pub fn builtin() -> Self {
        // Verified against the gateway's public /v1/models catalogue. Order is deliberate:
        // the builder uses the first mid model, reviewers can use the second family.
        let defaults = [
            (Strength::Cheap, vec!["openai/gpt-4.1-mini"]),
            (
                Strength::Mid,
                vec!["anthropic/claude-sonnet-4.5", "openai/gpt-4.1"],
            ),
            (Strength::Frontier, vec!["anthropic/claude-opus-4.5"]),
        ];
        Self {
            strengths: defaults
                .into_iter()
                .map(|(s, models)| {
                    (
                        s,
                        models
                            .into_iter()
                            .map(|m| ModelId::parse(m).expect("built-in model id"))
                            .collect(),
                    )
                })
                .collect(),
            roles: BTreeMap::new(),
            effort: BTreeMap::new(),
        }
    }

    pub fn from_config_json(text: Option<&str>) -> Result<Self, ConfigError> {
        let mut config = Self::builtin();
        let Some(text) = text else {
            return Ok(config);
        };
        let root: Value = serde_json::from_str(text).map_err(|_| error("$", "use valid JSON."))?;
        let root = object(&root, "$")?;
        let Some(models) = root.get("models") else {
            return Ok(config);
        };
        let models = object(models, "models")?;
        keys(models, "models", &["strengths", "roles", "effort"])?;
        if let Some(strengths) = models.get("strengths") {
            for (name, value) in object(strengths, "models.strengths")? {
                let path = format!("models.strengths.{name}");
                let strength = Strength::parse(name)
                    .map_err(|_| error(&path, "strengths must be cheap, mid or frontier."))?;
                let models = match value {
                    Value::String(_) => vec![model(value, &path)?],
                    Value::Array(list) if !list.is_empty() => list
                        .iter()
                        .enumerate()
                        .map(|(i, value)| model(value, &format!("{path}[{i}]")))
                        .collect::<Result<Vec<_>, _>>()?,
                    _ => {
                        return Err(error(
                            &path,
                            "give each strength a model id or a nonempty list of model ids.",
                        ));
                    }
                };
                config.strengths.insert(strength, models);
            }
        }
        if let Some(roles) = models.get("roles") {
            for (name, value) in object(roles, "models.roles")? {
                let path = format!("models.roles.{name}");
                if name != "reviewer" {
                    Role::parse(name).map_err(|_| {
                        error(
                            &path,
                            "use a supported role; reviewers need reviewer.<id>. Remove advisor.",
                        )
                    })?;
                }
                let setting = match value {
                    Value::String(text) => RoleSetting {
                        choice: choice(text, &path)?,
                        effort: None,
                    },
                    Value::Object(obj) => {
                        keys(obj, &path, &["strength", "model", "effort"])?;
                        let choice = match (obj.get("strength"), obj.get("model")) {
                            (Some(v), None) => {
                                let path = format!("{path}.strength");
                                Choice::Strength(Strength::parse(string(v, &path)?).map_err(
                                    |_| {
                                        error(
                                            &path,
                                            "choose cheap, mid or frontier for a role's strength.",
                                        )
                                    },
                                )?)
                            }
                            (None, Some(v)) => Choice::Model(model(v, &format!("{path}.model"))?),
                            _ => {
                                return Err(error(
                                    &path,
                                    "give a role exactly one of strength or model, plus optional effort.",
                                ));
                            }
                        };
                        RoleSetting {
                            choice,
                            effort: obj
                                .get("effort")
                                .map(|value| string(value, &format!("{path}.effort")))
                                .transpose()?
                                .map(str::to_string),
                        }
                    }
                    _ => {
                        return Err(error(
                            &path,
                            "give each role a strength, model id or object.",
                        ));
                    }
                };
                config.roles.insert(name.clone(), setting);
            }
        }
        if let Some(effort) = models.get("effort") {
            for (name, value) in object(effort, "models.effort")? {
                let path = format!("models.effort.{name}");
                let strength = Strength::parse(name)
                    .map_err(|_| error(&path, "effort keys must be cheap, mid or frontier."))?;
                config.effort.insert(strength, string(value, &path)?.into());
            }
        }
        Ok(config)
    }

    pub fn families(&self) -> BTreeSet<String> {
        self.strengths
            .values()
            .flatten()
            .chain(self.roles.values().filter_map(|r| match &r.choice {
                Choice::Model(m) => Some(m),
                _ => None,
            }))
            .map(|m| m.family().into())
            .collect()
    }
}

fn object<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>, ConfigError> {
    value
        .as_object()
        .ok_or_else(|| error(path, "use JSON objects for the file and models sections."))
}
fn keys(object: &Map<String, Value>, path: &str, allowed: &[&str]) -> Result<(), ConfigError> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(error(
            &format!("{path}.{key}"),
            &format!(
                "remove unknown key {path}.{key}; allowed keys are {}.",
                allowed.join(", ")
            ),
        ));
    }
    Ok(())
}
fn string<'a>(value: &'a Value, path: &str) -> Result<&'a str, ConfigError> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            error(
                path,
                "use a nonempty string for model ids, strengths and effort.",
            )
        })
}
fn model(value: &Value, path: &str) -> Result<ModelId, ConfigError> {
    ModelId::parse(string(value, path)?)
        .map_err(|_| error(path, "use family/name model ids, such as acme/medium."))
}
fn choice(text: &str, path: &str) -> Result<Choice, ConfigError> {
    if let Ok(strength) = Strength::parse(text) {
        return Ok(Choice::Strength(strength));
    }
    ModelId::parse(text).map(Choice::Model).map_err(|_| {
        error(
            path,
            "choose cheap, mid, frontier or a family/name model id.",
        )
    })
}
