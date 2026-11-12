use crate::Result;
use adlc_signals::SignalId;
pub use adlc_signals::reviewers::{ReviewerSpec, all, select};
use std::collections::BTreeSet;

include!(concat!(env!("OUT_DIR"), "/reviewers.rs"));

pub fn prompt(spec: &ReviewerSpec) -> &'static str {
    FILES
        .iter()
        .find(|(name, _)| *name == spec.prompt)
        .expect("validated prompt")
        .1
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
        return Err(
            "A reviewer prompt has no entry. Add it to crates/adlc-signals/reviewers.json.".into(),
        );
    }
    Ok(())
}
