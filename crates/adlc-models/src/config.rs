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
    pub fallback: RoleFallback,
}

/// The per-role `fallback` setting of a packet-only role resolved from a strength.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RoleFallback {
    /// Walk the remaining models of the role's strength.
    #[default]
    Strength,
    /// Call only the resolved model.
    Off,
    /// Fall back to this model only, at the role's strength limits.
    Model(ModelId),
}

#[derive(Debug, Clone)]
pub struct ModelsConfig {
    pub(crate) strengths: BTreeMap<Strength, Vec<ModelId>>,
    pub(crate) roles: BTreeMap<String, RoleSetting>,
    pub(crate) effort: BTreeMap<Strength, String>,
    /// Id prefixes of gateway aliases. Each model under one is its own family.
    pub(crate) virtual_families: BTreeSet<String>,
    /// `models.families`: the families that roles can resolve to. Absent allows every family.
    pub(crate) allowed_families: Option<BTreeSet<String>>,
}

impl ModelsConfig {
    pub fn builtin() -> Self {
        Self::from_config_json(None).expect("valid built-in models")
    }

    /// The config with `model` as the builder: the model that wrote the change. The review
    /// family rule then compares reviewers with it. A run whose main session made the change
    /// passes the session model (contract §7.4).
    #[must_use]
    pub fn with_builder(mut self, model: ModelId) -> Self {
        self.roles.insert(
            Role::Builder.as_str(),
            RoleSetting {
                choice: Choice::Model(model),
                effort: None,
                fallback: RoleFallback::Off,
            },
        );
        self
    }

    pub fn from_config_json(text: Option<&str>) -> Result<Self, ConfigError> {
        let defaults: Value =
            serde_json::from_str(crate::DEFAULT_MODELS).expect("built-in models are JSON");
        let mut config = Self {
            strengths: strengths(&defaults["strengths"]).expect("valid built-in strengths"),
            roles: BTreeMap::new(),
            effort: BTreeMap::new(),
            virtual_families: BTreeSet::new(),
            allowed_families: None,
        };
        let root: Value = match text {
            Some(text) => serde_json::from_str(text).map_err(|_| error("$", "use valid JSON."))?,
            None => serde_json::json!({}),
        };
        let root = object(&root, "$")?;
        // An existing models section owns its roles and strengths, unless it sets only
        // `families` (and `virtualFamilies`): then the built-in role choices still apply.
        // Do not add new pins behind a team's existing configuration.
        let models = object(root.get("models").unwrap_or(&defaults), "models")?;
        keys(
            models,
            "models",
            &[
                "strengths",
                "roles",
                "effort",
                "virtualFamilies",
                "families",
            ],
        )?;
        if let Some(prefixes) = models.get("virtualFamilies") {
            config.virtual_families = virtual_families(prefixes)?;
        }
        if let Some(list) = models.get("families") {
            config.allowed_families = Some(families(list)?);
        }
        if let Some(strengths) = models.get("strengths") {
            config.strengths.extend(self::strengths(strengths)?);
        }
        if let Some(allowed) = &config.allowed_families {
            for (strength, list) in &mut config.strengths {
                list.retain(|model| allowed.contains(model.family()));
                if list.is_empty() {
                    let name = strength.as_str();
                    return Err(error(
                        &format!("models.strengths.{name}"),
                        &format!(
                            "add a model of an allowed family to models.strengths.{name}, or add its family to models.families."
                        ),
                    ));
                }
            }
        }
        let allowed = config.allowed_families.clone();
        let mut role_sources: Vec<(&Value, Origin)> = Vec::new();
        if allowed.is_some()
            && !["roles", "strengths", "effort"]
                .iter()
                .any(|key| models.contains_key(*key))
        {
            role_sources.push((&defaults["roles"], Origin::BuiltIn));
        }
        if let Some(roles) = models.get("roles") {
            role_sources.push((roles, Origin::Repository));
        }
        for (roles, origin) in role_sources {
            for (name, value) in object(roles, "models.roles")? {
                let path = format!("models.roles.{name}");
                let canonical = if name != "reviewer" {
                    Some(
                        Role::parse(name)
                            .map_err(|_| {
                                error(
                                    &path,
                                    "use a supported role; reviewers need reviewer.<id>. Remove advisor.",
                                )
                            })?
                            .as_str(),
                    )
                } else {
                    None
                };
                if let Some(canonical) = canonical.as_ref()
                    && config.roles.contains_key(canonical)
                {
                    return Err(error(
                        &path,
                        "set only one of models.roles.triage and models.roles.judge; remove models.roles.judge.",
                    ));
                }
                let setting = match value {
                    Value::String(text) => RoleSetting {
                        choice: choice(text, &path)?,
                        effort: None,
                        fallback: RoleFallback::Strength,
                    },
                    Value::Object(obj) => {
                        keys(obj, &path, &["strength", "model", "effort", "fallback"])?;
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
                        let fallback = match obj.get("fallback") {
                            None => RoleFallback::Strength,
                            Some(value) => role_fallback(name, &choice, value, &path)?,
                        };
                        RoleSetting {
                            choice,
                            fallback,
                            effort: obj
                                .get("effort")
                                .map(|value| effort(value, &format!("{path}.effort")))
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
                let setting = match &allowed {
                    Some(allowed) => {
                        match limit_to_families(setting, name, allowed, origin, &path)? {
                            Some(setting) => setting,
                            None => continue,
                        }
                    }
                    None => setting,
                };
                config
                    .roles
                    .insert(canonical.unwrap_or_else(|| name.clone()), setting);
            }
        }
        if let Some(efforts) = models.get("effort") {
            for (name, value) in object(efforts, "models.effort")? {
                let path = format!("models.effort.{name}");
                let strength = Strength::parse(name)
                    .map_err(|_| error(&path, "effort keys must be cheap, mid or frontier."))?;
                config.effort.insert(strength, effort(value, &path)?.into());
            }
        }
        Ok(config)
    }

    /// The family of a model. A model under a virtual prefix is its own
    /// family, named by its full id; any other model's family is its prefix.
    pub fn family(&self, model: &ModelId) -> String {
        self.family_of(model.as_str())
    }

    /// The family of a model id as text, such as a harness-mapped model.
    pub fn family_of(&self, model: &str) -> String {
        let prefix = model.split_once('/').map_or(model, |(prefix, _)| prefix);
        if self.virtual_families.contains(prefix) {
            model.into()
        } else {
            prefix.into()
        }
    }

    /// Whether a model id, or the family of one, sits under a virtual prefix.
    /// A virtual family is the full model id, so the same check applies.
    pub fn is_virtual(&self, model: &str) -> bool {
        model
            .split_once('/')
            .is_some_and(|(prefix, _)| self.virtual_families.contains(prefix))
    }

    /// Whether a prefix is listed in `models.virtualFamilies`.
    pub fn is_virtual_prefix(&self, prefix: &str) -> bool {
        self.virtual_families.contains(prefix)
    }

    /// Virtual prefixes that no configured model uses.
    pub fn unused_virtual_families(&self) -> Vec<&str> {
        self.virtual_families
            .iter()
            .filter(|prefix| !self.models().any(|m| m.family() == prefix.as_str()))
            .map(String::as_str)
            .collect()
    }

    fn models(&self) -> impl Iterator<Item = &ModelId> {
        self.strengths
            .values()
            .flatten()
            .chain(self.roles.values().filter_map(|r| match &r.choice {
                Choice::Model(m) => Some(m),
                _ => None,
            }))
            .chain(self.roles.values().filter_map(|r| match &r.fallback {
                RoleFallback::Model(m) => Some(m),
                _ => None,
            }))
    }

    pub fn families(&self) -> BTreeSet<String> {
        self.models().map(|m| self.family(m)).collect()
    }

    /// `models.families`: the families that roles can resolve to. `None` allows every family.
    pub fn allowed_families(&self) -> Option<&BTreeSet<String>> {
        self.allowed_families.as_ref()
    }

    /// The models of one strength, in order. With `models.families`, only allowed ones.
    pub fn strength_models(&self, strength: Strength) -> &[ModelId] {
        &self.strengths[&strength]
    }

    pub fn reviewer_ids(&self) -> impl Iterator<Item = &str> {
        self.roles
            .keys()
            .filter_map(|role| role.strip_prefix("reviewer."))
    }

    pub fn sets_role(&self, name: &str) -> bool {
        self.roles.contains_key(name)
    }

    /// The explicit fallback model that the repository configures for `role`, or `None`.
    /// A role that names a strength or model string without a model-id `fallback` has no
    /// fallback reviewer for a time limit.
    pub fn role_fallback_model(&self, role: &Role) -> Option<ModelId> {
        let setting = self.roles.get(&role.as_str()).or_else(|| {
            if matches!(role, Role::Reviewer(_)) {
                self.roles.get("reviewer")
            } else {
                None
            }
        });
        match &setting?.fallback {
            RoleFallback::Model(model) => Some(model.clone()),
            _ => None,
        }
    }
}

fn strengths(value: &Value) -> Result<BTreeMap<Strength, Vec<ModelId>>, ConfigError> {
    object(value, "models.strengths")?
        .iter()
        .map(|(name, value)| {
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
            Ok((strength, models))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// A role of the built-in defaults: outside `families`, it steps aside.
    BuiltIn,
    /// A role that the repository sets: outside `families`, it is an error.
    Repository,
}

/// Applies `models.families` to one role. `None` drops a built-in role that the families
/// leave without a usable model.
fn limit_to_families(
    mut setting: RoleSetting,
    name: &str,
    allowed: &BTreeSet<String>,
    origin: Origin,
    path: &str,
) -> Result<Option<RoleSetting>, ConfigError> {
    let fix = "add its family to models.families, or pin a model of an allowed family.";
    if let Choice::Model(model) = &setting.choice
        && !allowed.contains(model.family())
    {
        return match origin {
            Origin::BuiltIn => Ok(None),
            Origin::Repository => Err(error(path, fix)),
        };
    }
    if let RoleFallback::Model(model) = &setting.fallback
        && !allowed.contains(model.family())
    {
        match origin {
            Origin::Repository => return Err(error(&format!("{path}.fallback"), fix)),
            Origin::BuiltIn => {
                // A reviewer that lost its other-family fallback could not follow the review
                // family rule from a pin, so it resolves from its strength instead.
                let reviewer = name == "reviewer" || name.starts_with("reviewer.");
                if reviewer {
                    return Ok(None);
                }
                setting.fallback = RoleFallback::Strength;
            }
        }
    }
    Ok(Some(setting))
}

fn families(value: &Value) -> Result<BTreeSet<String>, ConfigError> {
    let path = "models.families";
    let list = value
        .as_array()
        .filter(|list| !list.is_empty())
        .ok_or_else(|| {
            error(
                path,
                "give a nonempty list of families, such as [\"anthropic\"], without a slash.",
            )
        })?;
    let mut found = BTreeSet::new();
    for (i, value) in list.iter().enumerate() {
        let path = format!("{path}[{i}]");
        let family = string(value, &path)?;
        if family
            .chars()
            .any(|c| c == '/' || c.is_whitespace() || c.is_control())
        {
            return Err(error(
                &path,
                "use a family name without a slash or spaces, such as anthropic.",
            ));
        }
        if !found.insert(family.to_string()) {
            return Err(error(&path, "remove the duplicate family."));
        }
    }
    Ok(found)
}

fn virtual_families(value: &Value) -> Result<BTreeSet<String>, ConfigError> {
    let path = "models.virtualFamilies";
    let fix = "give a list of model id prefixes, such as [\"virt\"], without a slash.";
    let list = value.as_array().ok_or_else(|| error(path, fix))?;
    list.iter()
        .enumerate()
        .map(|(i, value)| {
            let path = format!("{path}[{i}]");
            let prefix = string(value, &path)?;
            if prefix
                .chars()
                .any(|c| c == '/' || c.is_whitespace() || c.is_control())
            {
                return Err(error(&path, fix));
            }
            Ok(prefix.to_string())
        })
        .collect()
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
fn effort<'a>(value: &'a Value, path: &str) -> Result<&'a str, ConfigError> {
    let effort = string(value, path)?;
    if effort
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '#' | '/'))
    {
        return Err(error(
            path,
            "use a single word such as low, medium or high.",
        ));
    }
    Ok(effort)
}
fn role_fallback(
    role: &str,
    choice: &Choice,
    value: &Value,
    path: &str,
) -> Result<RoleFallback, ConfigError> {
    let path = format!("{path}.fallback");
    let packet_only =
        role == "reviewer" || role == "second-opinion" || role.starts_with("reviewer.");
    if !packet_only {
        return Err(error(
            &path,
            "remove fallback; only reviewer, reviewer.<id> and second-opinion take a fallback setting.",
        ));
    }
    if matches!(choice, Choice::Model(_)) && !value.is_string() {
        return Err(error(
            &path,
            "give a pinned role a model id as fallback, or remove fallback.",
        ));
    }
    match value {
        Value::Bool(true) => Ok(RoleFallback::Strength),
        Value::Bool(false) => Ok(RoleFallback::Off),
        Value::String(_) => Ok(RoleFallback::Model(model(value, &path)?)),
        _ => Err(error(
            &path,
            "use false to turn fallback off, true for the strength order, or a family/name model id.",
        )),
    }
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
