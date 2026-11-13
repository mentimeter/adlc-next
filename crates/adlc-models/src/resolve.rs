//! Resolve role → strength → model, then apply the review family rule.

use crate::config::Choice;
use crate::{ModelId, ModelsConfig, Role, Strength};

#[derive(Debug, Clone)]
pub struct Resolution {
    pub role: Role,
    pub model: ModelId,
    pub family: String,
    pub strength: Option<Strength>,
    pub effort: Option<String>,
    pub timeout: std::time::Duration,
    pub same_family: bool,
    pub note: Option<String>,
}

pub fn resolve(cfg: &ModelsConfig, role: &Role) -> Resolution {
    let setting = cfg.roles.get(&role.as_str()).or_else(|| {
        if matches!(role, Role::Reviewer(_)) {
            cfg.roles.get("reviewer")
        } else {
            None
        }
    });
    let (model, strength) = match setting.map(|r| &r.choice) {
        Some(Choice::Model(model)) => (model.clone(), None),
        other => {
            let strength = match other {
                Some(Choice::Strength(s)) => *s,
                _ => role.default_strength(),
            };
            (cfg.strengths[&strength][0].clone(), Some(strength))
        }
    };
    let effort = setting
        .and_then(|s| s.effort.clone())
        .or_else(|| strength.and_then(|s| cfg.effort.get(&s).cloned()));
    Resolution {
        role: role.clone(),
        family: model.family().into(),
        model,
        strength,
        effort,
        timeout: strength
            .unwrap_or_else(|| role.default_strength())
            .timeout(),
        same_family: false,
        note: None,
    }
}

pub fn resolve_reviewer(cfg: &ModelsConfig, role: &Role, builder: &Resolution) -> Resolution {
    let mut reviewer = resolve(cfg, role);
    if !matches!(role, Role::Reviewer(_)) || reviewer.family != builder.family {
        return reviewer;
    }
    let strength = reviewer.strength.unwrap_or(Strength::Mid);
    let strengths = std::iter::once(strength).chain(
        [Strength::Mid, Strength::Frontier, Strength::Cheap]
            .into_iter()
            .filter(|s| *s != strength),
    );
    let original_strength = reviewer.strength;
    let original_effort = reviewer.effort.clone();
    let mut candidates = strengths
        .flat_map(|s| {
            let effort = if Some(s) == original_strength {
                original_effort.clone()
            } else {
                cfg.effort.get(&s).cloned()
            };
            cfg.strengths[&s]
                .iter()
                .map(move |model| (model, Some(s), effort.clone()))
        })
        .chain(
            cfg.roles
                .values()
                .filter_map(|setting| match &setting.choice {
                    Choice::Model(model) => Some((model, None, setting.effort.clone())),
                    Choice::Strength(_) => None,
                }),
        );
    if let Some((model, strength, effort)) = candidates.find(|(m, ..)| m.family() != builder.family)
    {
        reviewer.note = Some(format!(
            "Replaced {} with {} to review from another model family.",
            reviewer.model.as_str(),
            model.as_str()
        ));
        reviewer.model = model.clone();
        reviewer.family = model.family().into();
        reviewer.strength = strength;
        reviewer.timeout = strength
            .unwrap_or_else(|| role.default_strength())
            .timeout();
        reviewer.effort = effort;
    } else {
        reviewer.same_family = cfg
            .families()
            .iter()
            .all(|family| *family == builder.family);
        reviewer.note = Some("Only one family is configured; the review uses the builder's family. Add another family to models.strengths or a role's pinned model in .adlc/config.json.".into());
    }
    reviewer
}

impl Resolution {
    /// The harness handoff has exactly the four fields from contract 7.2.
    pub fn dispatch(&self, brief: &str) -> serde_json::Value {
        serde_json::json!({"role":self.role.as_str(), "model":self.model.as_str(), "effort":self.effort, "brief":brief})
    }
}

pub fn resolve_second_opinion(
    cfg: &ModelsConfig,
    _builder: &Resolution,
    _reviewer_families: &[String],
) -> Result<Resolution, String> {
    Ok(resolve(cfg, &Role::SecondOpinion))
}
