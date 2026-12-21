//! The practices of the run base's external packs, as signal rules (contract §5, "Practice
//! signals").
use adlc_packs::external::Loaded;
use adlc_signals::{SignalSet, Source, practice};
use std::path::Path;

/// The rules of every practice of every active external pack of the config at `base`. A base
/// whose packs the core cannot read gives no rules: the checks of the run refuse such a base
/// where they read the packs.
pub(crate) fn rules_at(top: &Path, base: Option<&str>) -> Vec<practice::Rule> {
    super::rule_packs_at(top, base)
        .map(|choice| rules_of(&choice.external))
        .unwrap_or_default()
}

/// `<pack id>/<practice id>` of every practice of an active external pack at `base`, sorted.
pub(crate) fn declared(top: &Path, base: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = rules_at(top, base)
        .into_iter()
        .filter_map(|rule| rule.id.strip_prefix(practice::PREFIX).map(String::from))
        .collect();
    names.sort();
    names
}

fn rules_of(packs: &[adlc_packs::external::External]) -> Vec<practice::Rule> {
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
                criterion: item
                    .when
                    .judge_text
                    .as_deref()
                    .map(adlc_review::scrub::scrub),
            });
        }
    }
    rules
}

/// Raise the practices whose `when.signals` name a signal that the run has. Call it after every
/// change of the run's signals.
pub(crate) fn close(signals: &mut SignalSet, rules: &[practice::Rule]) {
    if rules.iter().all(|rule| rule.signals.is_empty()) {
        return;
    }
    let present: Vec<(String, Source)> = signals
        .iter()
        .map(|signal| (signal.id.as_str().to_owned(), signal.from))
        .collect();
    signals.merge_practice(practice::from_signals(rules, &present));
}

/// The practice ids that a list of questions holds, to compare two lists.
pub(crate) fn question_ids(questions: &[adlc_signals::PracticeQuestion]) -> Vec<&str> {
    questions
        .iter()
        .map(|question| question.id.as_str())
        .collect()
}
