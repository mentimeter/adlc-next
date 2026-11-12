use crate::Result;
use adlc_signals::{SignalId, SignalSet};
use serde::Deserialize;
use std::{collections::BTreeSet, sync::OnceLock};

include!(concat!(env!("OUT_DIR"), "/reviewers.rs"));

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerSpec {
    pub id: String,
    pub signals: Vec<String>,
    pub prompt: String,
}
pub fn all() -> &'static [ReviewerSpec] {
    static SPECS: OnceLock<Vec<ReviewerSpec>> = OnceLock::new();
    SPECS.get_or_init(|| {
        let text = FILES
            .iter()
            .find(|(name, _)| *name == "reviewers.json")
            .expect("embedded reviewer data")
            .1;
        let mut specs: Vec<ReviewerSpec> =
            serde_json::from_str(text).expect("valid embedded reviewer data");
        specs.sort_by(|a, b| a.id.cmp(&b.id));
        specs
    })
}
pub fn prompt(spec: &ReviewerSpec) -> &'static str {
    FILES
        .iter()
        .find(|(name, _)| *name == spec.prompt)
        .expect("validated prompt")
        .1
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
pub fn validate() -> Result<()> {
    let mut ids = BTreeSet::new();
    let mut prompts = BTreeSet::new();
    for spec in all() {
        adlc_models::Role::parse(&format!("reviewer.{}", spec.id))?;
        if !ids.insert(&spec.id)
            || spec.signals.is_empty()
            || spec.signals.iter().any(|id| SignalId::parse(id).is_none())
            || !prompts.insert(spec.prompt.as_str())
            || !FILES
                .iter()
                .any(|(name, text)| *name == spec.prompt && !text.trim().is_empty())
        {
            return Err("Invalid reviewer data. Give every reviewer unique data, valid signals and a nonempty prompt.".into());
        }
    }
    if FILES
        .iter()
        .any(|(name, _)| name.ends_with(".md") && !prompts.contains(name))
    {
        return Err("A reviewer prompt has no entry. Add it to reviewers.json.".into());
    }
    Ok(())
}
