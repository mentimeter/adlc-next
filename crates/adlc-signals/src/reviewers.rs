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
    pub when: Option<When>,
    #[serde(rename = "rulePack")]
    pub rule_pack: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct When {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub repo_paths: bool,
    pub files: Option<u64>,
    pub modules: Option<u64>,
}

pub fn valid_pattern(pattern: &str) -> bool {
    !pattern.is_empty()
        && !pattern.contains(['\\', ':', '\0'])
        && pattern
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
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
            || (spec.signals.is_empty() && spec.when.is_none())
            || spec.signals.iter().any(|id| SignalId::parse(id).is_none())
            || !spec.prompt.ends_with(".md")
            || spec.prompt.contains(['/', '\\'])
            || spec.rule_pack.as_ref().is_some_and(|pack| {
                pack.is_empty() || !pack.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
            })
            || spec.when.as_ref().is_some_and(|when| {
                (when.paths.is_empty() && when.files.is_none() && when.modules.is_none())
                    || when
                        .paths
                        .iter()
                        .any(|p| !valid_pattern(p) || *p != p.to_ascii_lowercase())
                    || [when.files, when.modules]
                        .into_iter()
                        .flatten()
                        .any(|n| !(1..=10000).contains(&n))
            })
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
    select_matching(|id| signals.contains(id))
}

pub(crate) fn for_signal(signal: SignalId) -> Vec<String> {
    select_matching(|id| id == signal)
}

fn select_matching(matches: impl Fn(SignalId) -> bool) -> Vec<String> {
    all()
        .iter()
        .filter(|spec| {
            spec.signals
                .iter()
                .any(|id| SignalId::parse(id).is_some_and(&matches))
        })
        .map(|spec| spec.id.clone())
        .collect()
}
