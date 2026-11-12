//! The shared reviewer-to-signal mapping. Prompts live in the review crate.
use crate::{SignalId, SignalSet};
use adlc_models::Role;
use serde::Deserialize;
use std::{collections::BTreeSet, sync::OnceLock};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerSpec {
    pub id: String,
    pub signals: Vec<String>,
    pub prompt: String,
}

pub fn parse(text: &str) -> Result<Vec<ReviewerSpec>, String> {
    let invalid = || {
        "Invalid reviewer data. Use unique reviewer ids, known signals and one prompt file per reviewer.".to_string()
    };
    let mut specs: Vec<ReviewerSpec> = serde_json::from_str(text).map_err(|_| invalid())?;
    let mut ids = BTreeSet::new();
    let mut prompts = BTreeSet::new();
    for spec in &specs {
        Role::parse(&format!("reviewer.{}", spec.id))?;
        if !ids.insert(&spec.id)
            || !prompts.insert(&spec.prompt)
            || spec.signals.is_empty()
            || spec.signals.iter().any(|id| SignalId::parse(id).is_none())
            || !spec.prompt.ends_with(".md")
            || spec.prompt.contains(['/', '\\'])
        {
            return Err(invalid());
        }
    }
    specs.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(specs)
}

pub fn all() -> &'static [ReviewerSpec] {
    static SPECS: OnceLock<Vec<ReviewerSpec>> = OnceLock::new();
    SPECS.get_or_init(|| {
        parse(include_str!("../reviewers.json")).expect("validated embedded reviewer data")
    })
}

pub fn select(signals: &SignalSet) -> Vec<String> {
    all()
        .iter()
        .filter(|spec| {
            spec.signals
                .iter()
                .any(|id| SignalId::parse(id).is_some_and(|id| signals.contains(id)))
        })
        .map(|spec| spec.id.clone())
        .collect()
}
