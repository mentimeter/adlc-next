//! The level that `start` chose, each later change to it with its cause, and the facts of the
//! final diff that `stats --records` reads (contract §5, "Run levels", and §7.2, "Level in the
//! record").
//!
//! The history lives in `signals.json` beside the derived level, so a change and the level
//! that it set are written together. Run state and the run record hold a copy.

use crate::git::Repo;
use crate::state::{AnswerBy, RunState};
use adlc_signals::steps::{LevelEffect, LightFit};
use adlc_signals::{PracticeSignal, Signal, SignalId, Source, WideCounts};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The most level changes that ADLC keeps. A later change is left out.
pub const MAX_CHANGES: usize = 20;

/// The level that `start` chose, the level when ADLC wrote the record, and the change
/// history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Level {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(default, rename = "final", skip_serializing_if = "Option::is_none")]
    pub final_level: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<LevelChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<LevelDiff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gates: Option<Gates>,
}

/// One change of a run's level, with its cause. It holds no reason text, path, file content or
/// request text: only the levels, the step, a signal or practice id, an origin, a finding id
/// and a tag, and the counted size of a light-limit raise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelChange {
    pub from: String,
    pub to: String,
    pub at: String,
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modules: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_lines: Option<u64>,
}

/// The counted production size of the final diff and the `light` line limit that applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelDiff {
    pub lines: u64,
    pub files: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modules: Option<u64>,
    pub light_lines: u64,
}

/// The count of answers that a person settled and answers that the policy settled, split as
/// the `gate-record` counts them (contract §9.2, "Close evidence").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gates {
    pub person: u64,
    pub policy: u64,
}

/// Where a newly added signal came from, when its source alone does not say. The hint matches
/// the signal id and reason.
#[derive(Debug, Clone)]
pub(crate) struct SignalOrigin {
    pub id: String,
    pub reason: String,
    pub origin: String,
    pub tag: Option<String>,
}

impl SignalOrigin {
    pub(crate) fn new(id: &str, reason: &str, origin: &str, tag: Option<&str>) -> Self {
        Self {
            id: id.to_owned(),
            reason: reason.to_owned(),
            origin: origin.to_owned(),
            tag: tag.map(str::to_owned),
        }
    }
}

/// One new signal or practice that may have raised the level.
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub id: String,
    pub origin: String,
    pub tag: Option<String>,
    pub effect: LevelEffect,
    /// A signal with no level effect that takes the run off the `minimal` path.
    pub breaks_minimal: bool,
}

/// The facts that decide the cause of one level change.
pub(crate) struct Facts<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub at: &'a str,
    pub candidates: Vec<Candidate>,
    pub floor_raised: bool,
    pub plan_ungated: bool,
    pub plan_practice: Option<String>,
    pub rules_unavailable: bool,
    pub scope_failed: bool,
    pub scope_counts: Option<WideCounts>,
    pub fit: Option<&'a LightFit>,
}

fn blank(from: &str, to: &str, at: &str, origin: &str) -> LevelChange {
    LevelChange {
        from: from.into(),
        to: to.into(),
        at: at.into(),
        origin: origin.into(),
        signal: None,
        tag: None,
        lines: None,
        files: None,
        modules: None,
        light_lines: None,
    }
}

/// The origin and tag of a signal that a hint does not name.
fn origin_of_source(from: Source, reason: &str) -> (String, Option<String>) {
    let judge = is_judge_reason(reason);
    let origin = match (from, judge) {
        (Source::Request, true) => "request judge",
        (Source::Request, false) => "request rule",
        (Source::Diff, true) => "diff judge",
        (Source::Diff, false) => "diff rule",
        (Source::RepoConfig, _) => "repo config",
        (Source::Ci, _) => "ci",
        (Source::Chain, _) => "chain",
        (Source::Branch, _) => "branch",
    };
    (origin.into(), None)
}

/// Whether a signal reason came from a judge, including its conservative fallbacks.
fn is_judge_reason(reason: &str) -> bool {
    reason.starts_with("judge")
        || reason.starts_with("harness judge")
        || reason.starts_with("no judge")
        || reason == adlc_signals::judge::GATED
}

/// A finding id that the record may keep. Other text is left out.
pub(crate) fn clean_finding(id: &str) -> Option<String> {
    let valid = !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    valid.then(|| id.to_owned())
}

/// The finding id and tag of a review tag reason, such as
/// `review: R1-correctness-2 (hard-to-undo) A reason.`.
fn review_parts(reason: &str) -> Option<(String, Option<String>)> {
    let rest = reason.strip_prefix("review: ")?;
    let (id, tail) = rest.split_once(' ')?;
    let tag = tail
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(')'))
        .map(|(tag, _)| tag)
        .filter(|tag| matches!(*tag, "sensitive" | "contract" | "hard-to-undo"))
        .map(str::to_owned);
    Some((clean_finding(id).unwrap_or_else(|| "review".into()), tag))
}

fn hint_for(hints: &[SignalOrigin], id: &str, reason: &str) -> Option<(String, Option<String>)> {
    let hint = hints
        .iter()
        .find(|hint| hint.id == id && hint.reason == reason)
        .or_else(|| hints.iter().find(|hint| hint.id == id))?;
    Some((hint.origin.clone(), hint.tag.clone()))
}

/// The origin and tag of a signal. A review tag keeps its finding id as the origin and its tag.
pub(crate) fn origin_for_signal(
    signal: &Signal,
    hints: &[SignalOrigin],
) -> (String, Option<String>) {
    if let Some(found) = hint_for(hints, signal.id.as_str(), &signal.reason) {
        return found;
    }
    if signal.id == SignalId::SensitiveCode
        && let Some(parts) = review_parts(&signal.reason)
    {
        return parts;
    }
    origin_of_source(signal.from, &signal.reason)
}

/// The origin of a practice signal.
pub(crate) fn origin_for_practice(
    practice: &PracticeSignal,
    hints: &[SignalOrigin],
) -> (String, Option<String>) {
    if let Some(found) = hint_for(hints, &practice.id, &practice.reason) {
        return found;
    }
    if let Some(parts) = review_parts(&practice.reason) {
        return parts;
    }
    origin_of_source(practice.from, &practice.reason)
}

fn pick_level_signal<'a>(facts: &'a Facts, to: &str) -> Option<&'a Candidate> {
    let want = match to {
        "deep" => LevelEffect::Deep,
        "full" => LevelEffect::AtLeastFull,
        _ => return None,
    };
    facts
        .candidates
        .iter()
        .filter(|candidate| candidate.effect == want)
        .min_by(|a, b| a.id.cmp(&b.id))
}

fn pick_minimal_breaker<'a>(facts: &'a Facts) -> Option<&'a Candidate> {
    facts
        .candidates
        .iter()
        .filter(|candidate| candidate.effect == LevelEffect::None && candidate.breaks_minimal)
        .min_by(|a, b| a.id.cmp(&b.id))
}

fn from_candidate(from: &str, to: &str, at: &str, candidate: &Candidate) -> LevelChange {
    let mut change = blank(from, to, at, &candidate.origin);
    change.signal = Some(candidate.id.clone());
    change.tag = candidate.tag.clone();
    change
}

fn wide_signal(fit: &LightFit, to: &str) -> Option<String> {
    let deep = to == "deep";
    fit.wide
        .iter()
        .filter_map(|id| {
            let is_deep = adlc_signals::steps::level_effect(*id) == LevelEffect::Deep;
            (is_deep
                || (!deep && adlc_signals::steps::level_effect(*id) == LevelEffect::AtLeastFull))
                .then_some((*id, is_deep))
        })
        .min_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.as_str().cmp(b.0.as_str())))
        .map(|(id, _)| id.as_str().to_owned())
}

/// The cause of one level change. Checked in this order: a floor that raised the level, a new
/// signal with a level effect, a signal that left the `minimal` path on a `quick` start, then
/// the reason that a `light` candidate did not fit.
pub(crate) fn cause(facts: &Facts) -> LevelChange {
    let (from, to, at) = (facts.from, facts.to, facts.at);
    if facts.floor_raised {
        return blank(from, to, at, "level floor");
    }
    if let Some(candidate) = pick_level_signal(facts, to) {
        return from_candidate(from, to, at, candidate);
    }
    if (from == "quick" || to == "light")
        && let Some(candidate) = pick_minimal_breaker(facts)
    {
        return from_candidate(from, to, at, candidate);
    }
    if from != "light" {
        return blank(from, to, at, "unknown");
    }
    if !facts.plan_ungated {
        let mut change = blank(from, to, at, "plan gate");
        change.signal = facts.plan_practice.clone();
        return change;
    }
    if facts.rules_unavailable {
        return blank(from, to, at, "repo config");
    }
    if facts.scope_failed {
        let mut change = blank(from, to, at, "plan scope");
        if let Some(counts) = &facts.scope_counts {
            change.files = Some(counts.files);
            change.modules = counts.modules;
        }
        return change;
    }
    if let Some(fit) = facts.fit {
        if !fit.wide.is_empty() {
            let mut change = blank(from, to, at, "diff rule");
            change.signal = wide_signal(fit, to);
            return change;
        }
        let over_lines = fit.counts.lines > fit.light_lines;
        let over_modules = !fit.one_module;
        if over_lines || over_modules {
            let origin = match (over_lines, over_modules) {
                (true, true) => "light line and module limits",
                (true, false) => "light line limit",
                (false, true) => "light module limit",
                (false, false) => unreachable!("a fit that fits raises no level"),
            };
            let mut change = blank(from, to, at, origin);
            change.lines = Some(fit.counts.lines);
            change.files = Some(fit.counts.files);
            change.modules = fit.counts.modules;
            change.light_lines = Some(fit.light_lines);
            return change;
        }
    }
    blank(from, to, at, "unknown")
}

/// Keeps a change when the history has room.
pub(crate) fn push(changes: &mut Vec<LevelChange>, change: LevelChange) {
    if changes.len() < MAX_CHANGES {
        changes.push(change);
    }
}

/// Copies the level history and the current level from `run` into run state. `save` calls it
/// after it writes `signals.json`, so the copy is repaired after a lost state save.
pub(crate) fn mirror(st: &mut RunState, run: &crate::signals::RunSignals) {
    let Some(start) = &run.start_level else {
        return;
    };
    let mut level = st.level.take().unwrap_or_default();
    level.start = Some(start.clone());
    level.final_level = Some(run.derived.size.clone());
    level.changes = run.level_changes.clone();
    st.level = Some(level);
}

/// Counts the answers that a person settled and the answers that the policy settled, as the
/// `gate-record` counts them. Pipeline answers, proxy, leader, express, context, recommended,
/// agent and eval answers count in neither.
fn gates(st: &RunState) -> Gates {
    let count = |wanted: &[AnswerBy]| {
        st.answers
            .iter()
            .filter(|answer| wanted.contains(&answer.by))
            .count() as u64
    };
    Gates {
        person: count(&[AnswerBy::Owner, AnswerBy::Away]),
        policy: count(&[AnswerBy::Policy]),
    }
}

/// Counts the final diff from the trusted run base. `None` when the base, the configuration or
/// the diff cannot be read; a finish that cannot count still records the gates and history.
fn final_diff(repo: &Repo, st: &RunState, dir: &Path) -> Option<LevelDiff> {
    let text = crate::signals::config(&repo.top).ok()?;
    let current = adlc_signals::RepoRules::from_config_json(text.as_deref()).ok()?;
    let base = crate::signals::trusted_run_base(repo, st).ok()??;
    let base_rules = crate::signals::base_rules(&repo.top, Some(&base)).ok()?;
    let rules = base_rules.union(current);
    let fit = crate::signals::light_fit_at(&repo.top, dir, Some(&base), &rules).ok()??;
    Some(LevelDiff {
        lines: fit.counts.lines,
        files: fit.counts.files,
        modules: fit.counts.modules,
        light_lines: rules.light_lines(),
    })
}

/// Takes the facts of the final diff and the gates into run state at a finish (contract §7.2,
/// "Level in the record"). It does nothing for a run that recorded no level. It never blocks
/// the finish: a diff that cannot be counted leaves out `diff`.
pub(crate) fn take_final(repo: &Repo, st: &mut RunState, dir: &Path) {
    if st.level.is_none() {
        return;
    }
    let gates = gates(st);
    let diff = final_diff(repo, st, dir);
    if let Some(level) = st.level.as_mut() {
        level.gates = Some(gates);
        if let Some(diff) = diff {
            level.diff = Some(diff);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use adlc_signals::SignalId;

    fn candidate(id: &str, origin: &str, effect: LevelEffect, breaks_minimal: bool) -> Candidate {
        Candidate {
            id: id.into(),
            origin: origin.into(),
            tag: None,
            effect,
            breaks_minimal,
        }
    }

    fn facts<'a>(from: &'a str, to: &'a str, candidates: Vec<Candidate>) -> Facts<'a> {
        Facts {
            from,
            to,
            at: "plan",
            candidates,
            floor_raised: false,
            plan_ungated: true,
            plan_practice: None,
            rules_unavailable: false,
            scope_failed: false,
            scope_counts: None,
            fit: None,
        }
    }

    fn fit(lines: u64, modules: Option<u64>, one_module: bool) -> LightFit {
        LightFit {
            counts: WideCounts {
                lines,
                files: 1,
                modules,
            },
            one_module,
            wide: vec![],
            light_lines: 50,
        }
    }

    #[test]
    fn the_cause_of_a_level_change_is_the_first_matching_reason() {
        let deep_and_full = |to: &str| {
            cause(&facts(
                "light",
                to,
                vec![
                    candidate("sensitive-code", "R1", LevelEffect::Deep, true),
                    candidate(
                        "unclear-request",
                        "request judge",
                        LevelEffect::AtLeastFull,
                        true,
                    ),
                ],
            ))
        };
        let got = deep_and_full("deep");
        assert_eq!(
            (got.signal.as_deref(), got.origin.as_str()),
            (Some("sensitive-code"), "R1")
        );
        let got = deep_and_full("full");
        assert_eq!(
            (got.signal.as_deref(), got.origin.as_str()),
            (Some("unclear-request"), "request judge")
        );

        let tied = cause(&facts(
            "light",
            "full",
            vec![
                candidate("wide-change", "diff rule", LevelEffect::AtLeastFull, true),
                candidate("unclear-request", "planner", LevelEffect::AtLeastFull, true),
            ],
        ));
        assert_eq!(tied.signal.as_deref(), Some("unclear-request"));

        let mut floor = facts("light", "deep", vec![]);
        floor.floor_raised = true;
        let got = cause(&floor);
        assert_eq!(
            (got.signal.as_deref(), got.origin.as_str()),
            (None, "level floor")
        );

        let mut gate = facts("light", "full", vec![]);
        gate.plan_ungated = false;
        gate.plan_practice = Some("repository/sample/proof".into());
        let got = cause(&gate);
        assert_eq!(
            (got.origin.as_str(), got.signal.as_deref()),
            ("plan gate", Some("repository/sample/proof"))
        );

        let mut scope = facts("light", "full", vec![]);
        scope.scope_failed = true;
        scope.scope_counts = Some(WideCounts {
            lines: 10,
            files: 2,
            modules: Some(2),
        });
        let got = cause(&scope);
        assert_eq!(
            (got.origin.as_str(), got.files, got.modules),
            ("plan scope", Some(2), Some(2))
        );

        let mut scope_unknown = facts("light", "full", vec![]);
        scope_unknown.scope_failed = true;
        let got = cause(&scope_unknown);
        assert_eq!(
            (got.origin.as_str(), got.files, got.modules),
            ("plan scope", None, None)
        );

        let light = fit(63, Some(1), true);
        let mut line = facts("light", "full", vec![]);
        line.fit = Some(&light);
        let got = cause(&line);
        assert_eq!(
            (
                got.origin.as_str(),
                got.lines,
                got.files,
                got.modules,
                got.light_lines
            ),
            ("light line limit", Some(63), Some(1), Some(1), Some(50))
        );

        let module = fit(20, Some(2), false);
        let mut by_module = facts("light", "full", vec![]);
        by_module.fit = Some(&module);
        assert_eq!(cause(&by_module).origin, "light module limit");

        let both = fit(90, Some(3), false);
        let mut by_both = facts("light", "full", vec![]);
        by_both.fit = Some(&both);
        assert_eq!(cause(&by_both).origin, "light line and module limits");

        let mut wide_fit = fit(501, Some(1), true);
        wide_fit.wide = vec![SignalId::WideChange];
        let mut wide = facts("light", "full", vec![]);
        wide.fit = Some(&wide_fit);
        let got = cause(&wide);
        assert_eq!(
            (got.origin.as_str(), got.signal.as_deref()),
            ("diff rule", Some("wide-change"))
        );

        let quick = facts(
            "quick",
            "full",
            vec![candidate(
                "behavior-change",
                "diff judge",
                LevelEffect::None,
                true,
            )],
        );
        let got = cause(&quick);
        assert_eq!(
            (got.signal.as_deref(), got.origin.as_str()),
            (Some("behavior-change"), "diff judge")
        );

        let mut review = candidate(
            "sensitive-code",
            "R1-correctness-2",
            LevelEffect::Deep,
            true,
        );
        review.tag = Some("hard-to-undo".into());
        let got = cause(&facts("full", "deep", vec![review]));
        assert_eq!(
            (
                got.signal.as_deref(),
                got.origin.as_str(),
                got.tag.as_deref()
            ),
            (
                Some("sensitive-code"),
                "R1-correctness-2",
                Some("hard-to-undo")
            )
        );

        let got = cause(&facts("full", "deep", vec![]));
        assert_eq!(
            (got.signal.as_deref(), got.origin.as_str()),
            (None, "unknown")
        );
    }

    #[test]
    fn a_finding_id_is_kept_only_when_it_is_plain() {
        assert_eq!(
            clean_finding("R1-correctness-2").as_deref(),
            Some("R1-correctness-2")
        );
        assert_eq!(clean_finding("R1"), Some("R1".into()));
        assert_eq!(clean_finding("bad id"), None);
        assert_eq!(clean_finding(""), None);
        assert_eq!(clean_finding(&"a".repeat(81)), None);
        let got = review_parts("review: R1-correctness-2 (hard-to-undo) Weird \u{1b}text.");
        assert_eq!(
            got,
            Some(("R1-correctness-2".into(), Some("hard-to-undo".into())))
        );
        assert_eq!(
            review_parts("review: bad/id (sensitive) Text."),
            Some(("review".into(), Some("sensitive".into())))
        );
    }
}
