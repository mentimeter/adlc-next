use crate::Result;
use adlc_signals::SignalId;
pub use adlc_signals::reviewers::{ReviewerSpec, all, select};
use std::collections::BTreeSet;

include!(concat!(env!("OUT_DIR"), "/reviewers.rs"));

/// The fallback for callers without a saved signal set, not path-rule reviewers.
pub fn by_signal() -> Vec<String> {
    all()
        .iter()
        // Existing work is a core-owned claim, never a missing-signal fallback. A wide change
        // is a size, which the reviewer's own size rules already check.
        .filter(|spec| {
            spec.signals
                .iter()
                .any(|signal| signal != "existing-work" && signal != "wide-change")
        })
        .map(|spec| spec.id.clone())
        .collect()
}

pub fn prompt(spec: &ReviewerSpec) -> &'static str {
    FILES
        .iter()
        .find(|(name, _)| *name == spec.prompt)
        .expect("validated prompt")
        .1
}
pub fn instructions(spec: &ReviewerSpec) -> String {
    instructions_for(spec, false, false, false)
}
pub(crate) fn instructions_for(
    spec: &ReviewerSpec,
    new_tests: bool,
    changed_tests: bool,
    move_candidates: bool,
) -> String {
    let mut text = if spec.id == "tests" {
        prompt(spec)
            .split_inclusive('\n')
            .filter(|line| new_tests || !line.starts_with("- Judge each new test "))
            .filter(|line| changed_tests || !line.starts_with("- Compare each `changedTests` "))
            .filter(|line| move_candidates || !line.starts_with("- Treat `testMoveCandidates` "))
            .collect()
    } else {
        prompt(spec).to_string()
    };
    if let Some(pack) = &spec.rule_pack {
        text.push('\n');
        text.push_str(
            PACKS
                .iter()
                .find(|(name, _)| *name == format!("{pack}.md"))
                .expect("validated rule pack")
                .1,
        );
    }
    text
}
pub fn validate() -> Result<()> {
    let mut ids = BTreeSet::new();
    let mut prompts = BTreeSet::new();
    for spec in all() {
        adlc_models::Role::parse(&format!("reviewer.{}", spec.id))?;
        if !ids.insert(&spec.id)
            || (spec.signals.is_empty() && spec.when.is_none())
            || spec.signals.iter().any(|id| SignalId::parse(id).is_none())
            || !prompts.insert(spec.prompt.as_str())
            || !FILES
                .iter()
                .any(|(name, text)| *name == spec.prompt && !text.trim().is_empty())
        {
            return Err("Invalid reviewer data. Give every reviewer unique data, valid signals and a nonempty prompt.".into());
        }
        if spec.rule_pack.as_ref().is_some_and(|pack| {
            !PACKS
                .iter()
                .any(|(name, text)| *name == format!("{pack}.md") && !text.trim().is_empty())
        }) {
            return Err(
                "Unknown reviewer rule pack. Add a nonempty built-in rule pack and retry.".into(),
            );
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
