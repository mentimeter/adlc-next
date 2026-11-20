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
    if reviewer.strength.is_none() && cfg.families().len() > 1 {
        reviewer.same_family = true;
        reviewer.note = Some(format!(
            "Kept pinned {}, which shares the builder's family ({}). The family rule advises another family: pin a model from another family, or use a strength, to follow it.",
            reviewer.model.as_str(),
            builder.family
        ));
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
    /// Bypass repository model and effort settings for the process-owned owner.
    pub fn eval_owner(model: ModelId) -> Self {
        Self {
            role: Role::EvalOwner,
            family: model.family().into(),
            model,
            strength: None,
            effort: None,
            timeout: Strength::Cheap.timeout(),
            same_family: false,
            note: None,
        }
    }

    /// Map gateway and role names using only the adapter's report (contract 7.2).
    pub fn dispatch(&self, brief: &str, harness: Option<&crate::Harness>) -> serde_json::Value {
        crate::harness_dispatch(
            harness,
            &self.role.as_str(),
            Some(self.model.as_str()),
            self.effort.as_deref(),
            brief,
        )
    }
}

pub fn resolve_second_opinion(
    cfg: &ModelsConfig,
    builder: &Resolution,
    reviewer_families: &[String],
) -> Result<Resolution, String> {
    let mut preferred = resolve(cfg, &Role::SecondOpinion);
    if preferred.strength.is_none() {
        if preferred.family == builder.family {
            return Err("Second-opinion cannot review the builder's family. Pin a model from another family in .adlc/config.json, then ask the owner to start a new run.".into());
        }
        if reviewer_families.contains(&preferred.family) {
            preferred.note = Some("Pinned second-opinion uses the reviewers' family. Pin a model from a third family in .adlc/config.json to use another family.".into());
        }
        return Ok(preferred);
    }
    let mut candidates = vec![preferred.clone()];
    for strength in [Strength::Frontier, Strength::Mid, Strength::Cheap] {
        for model in &cfg.strengths[&strength] {
            let mut candidate = preferred.clone();
            candidate.model = model.clone();
            candidate.family = model.family().into();
            candidate.strength = Some(strength);
            candidate.timeout = strength.timeout();
            candidate.effort = if preferred.strength == Some(strength) {
                preferred.effort.clone()
            } else {
                cfg.effort.get(&strength).cloned()
            };
            candidates.push(candidate);
        }
    }
    for setting in cfg.roles.values() {
        if let Choice::Model(model) = &setting.choice {
            let mut candidate = preferred.clone();
            candidate.model = model.clone();
            candidate.family = model.family().into();
            candidate.strength = None;
            candidate.effort = setting.effort.clone();
            candidates.push(candidate);
        }
    }
    let other_family = |candidate: &&Resolution| candidate.family != builder.family;
    let third_family = candidates
        .iter()
        .filter(other_family)
        .find(|candidate| !reviewer_families.contains(&candidate.family));
    if let Some(candidate) = third_family.or_else(|| candidates.iter().find(other_family)) {
        let mut candidate = candidate.clone();
        let mut notes = vec![];
        if third_family.is_none() {
            notes.push("No third family is configured; second-opinion uses the reviewers' family. Add a third family to models.strengths or a pinned role in .adlc/config.json.".to_string());
        }
        if matches!(candidate.strength, Some(Strength::Mid | Strength::Cheap)) {
            notes.push(format!(
                "Second-opinion uses {} below frontier strength, at the best strength available in the selected family.",
                candidate.model.as_str()
            ));
        }
        candidate.note = (!notes.is_empty()).then(|| notes.join(" "));
        return Ok(candidate);
    }
    Err("Second-opinion cannot review the builder's family. Add another family to models.strengths or a pinned role in .adlc/config.json, then ask the owner to start a new run.".into())
}
