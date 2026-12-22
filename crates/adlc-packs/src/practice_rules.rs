//! The practices of external packs as signal rules and as proof file globs (contract §5,
//! "Practice signals"). The core reads them from the packs of the run base, and the gate reads
//! them from the packs of the pull request's base.
use crate::external::{External, Loaded};
use adlc_signals::practice;

/// The rules of every practice of every active external pack. `criterion` prepares the pack
/// prose that goes to the judge, such as a scrubber.
pub fn rules_of(packs: &[External], criterion: impl Fn(&str) -> String) -> Vec<practice::Rule> {
    let mut rules = Vec::new();
    for external in packs {
        let Loaded::Active(pack) = &external.state else {
            continue;
        };
        for item in &pack.practices {
            rules.push(practice::Rule {
                id: item.signal_id(&pack.id),
                scope: external.config.paths.clone(),
                paths: item.when.paths.clone(),
                exclude: item.when.exclude.clone(),
                changed_lines: item.when.changed_lines.clone(),
                signals: item.when.signals.clone(),
                measure: item.measure.is_some(),
                static_only: item
                    .measure
                    .as_ref()
                    .is_some_and(|measure| measure.at == crate::external::At::StaticChecks),
                plan: item.plan.is_some(),
                review: item.review.is_some(),
                criterion: item.when.judge_text.as_deref().map(&criterion),
            });
        }
    }
    rules
}

/// The globs of the proof files and the registries of every practice of every active external
/// pack, sorted and without repeats.
pub fn proof_globs(packs: &[External]) -> Vec<String> {
    let mut globs: Vec<String> = packs
        .iter()
        .filter_map(|external| match &external.state {
            Loaded::Active(pack) => Some(pack),
            _ => None,
        })
        .flat_map(|pack| &pack.practices)
        .filter_map(|practice| practice.files.as_ref())
        .flat_map(|files| files.paths.iter().chain(&files.registries).cloned())
        .collect();
    globs.sort();
    globs.dedup();
    globs
}
