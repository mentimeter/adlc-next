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
    let mut candidates =
        strengths
            .flat_map(|s| cfg.strengths[&s].iter())
            .chain(
                cfg.roles
                    .values()
                    .filter_map(|setting| match &setting.choice {
                        Choice::Model(model) => Some(model),
                        Choice::Strength(_) => None,
                    }),
            );
    if let Some(model) = candidates.find(|m| m.family() != builder.family) {
        reviewer.note = Some(format!(
            "Replaced {} with {} to review from another model family.",
            reviewer.model.as_str(),
            model.as_str()
        ));
        reviewer.model = model.clone();
        reviewer.family = model.family().into();
    } else {
        reviewer.same_family = cfg
            .families()
            .iter()
            .all(|family| *family == builder.family);
        reviewer.note = Some("Only one family is configured; the review uses the builder's family. Add another family to models.strengths or a role's pinned model in .adlc/config.json.".into());
    }
    reviewer
}
