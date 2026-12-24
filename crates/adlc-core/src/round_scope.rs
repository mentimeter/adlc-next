//! The scope of a feedback round after a finished run: the round's own change and the risks
//! it carries from earlier work (contract §6, "Round scope").
//!
//! The pull request keeps its recorded level. Each held step still records a statement on the
//! new tree. The work inside the steps follows the change from the round's baseline to HEAD.

use crate::{refusal::Refusal, signals::TestFiles, state};
use adlc_evidence::{Statement, StepResult};
use adlc_signals::{SignalId, SignalSet, Source, steps::RoundWork};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// The schema of the run-folder file that keeps a round's computed scope.
pub(crate) const SCOPE_SCHEMA: &str = "adlc.round-scope/1";
/// The run-folder file that keeps the round's computed scope for the current tree.
pub(crate) const SCOPE_FILE: &str = "round-scope.json";

/// The computed work of one feedback round, keyed by its round number and HEAD tree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Scope {
    pub schema: String,
    pub round: u64,
    pub tree: String,
    pub baseline: String,
    /// Why the round runs at pull-request scope, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<String>,
    pub work: RoundWork,
    /// The carried risk kinds that applied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carried: Vec<String>,
    /// The signal ids of the round's change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<String>,
}

/// The round record of the latest feedback round that is open at `open`, unless it is a
/// resolution round or its build is still ahead.
fn active_round(dir: &Path, open: usize) -> Option<Value> {
    let round = crate::reopen::latest_round(dir)?;
    if round.get("resolution").is_some() {
        return None;
    }
    let build = round["build"].as_u64()? as usize;
    (build <= open).then_some(round)
}

/// The tree-ish that a feedback round starts from: the `replay` tree after an update merge,
/// else the certified commit.
pub(crate) fn baseline_of(round: &Value) -> Option<(String, bool)> {
    if let Some(replay) = round.get("replay").and_then(Value::as_str) {
        return Some((replay.to_owned(), true));
    }
    round
        .get("base")
        .and_then(Value::as_str)
        .map(|base| (base.to_owned(), false))
}

/// The round baseline that limits test selection, when this run has a feedback round whose
/// change can use a baseline: the baseline is an ancestor, the config leaves broad tests to
/// CI, and the certified build did not pass through a flaky rerun.
pub(crate) fn test_base(top: &Path, dir: &Path, run: &str, open: usize) -> Option<String> {
    let round = active_round(dir, open)?;
    let (baseline, replay) = baseline_of(&round)?;
    let base = round.get("base").and_then(Value::as_str)?;
    if !crate::signals::is_ancestor(top, base, "HEAD").ok()? {
        return None;
    }
    if replay && !is_tree(top, &baseline) {
        return None;
    }
    adlc_packs::config::ci_checks(top, adlc_packs::config::At::Run(dir))
        .ok()
        .flatten()?;
    if previous_build_was_flaky(top, run) {
        return None;
    }
    let Ok(diff) = adlc_signals::diff_between_renames(top, &baseline, "HEAD") else {
        return None;
    };
    if changed_paths(&diff)
        .iter()
        .any(|path| manifest_or_config(path))
    {
        return None;
    }
    Some(baseline)
}

/// Whether `value` names a tree object.
fn is_tree(top: &Path, value: &str) -> bool {
    adlc_evidence::git_read_command(top)
        .ok()
        .and_then(|mut command| {
            command.args(["cat-file", "-t", value]);
            adlc_evidence::git_output(&mut command, &[]).ok()
        })
        .is_some_and(|out| out.status.success() && out.stdout.trim_ascii() == b"tree".as_slice())
}

/// Whether the last build statement before the round passed through a flaky rerun. A build
/// that passed through a flaky rerun is never a baseline (contract §6, "Round scope").
fn previous_build_was_flaky(top: &Path, run: &str) -> bool {
    let Ok(entries) = adlc_evidence::read_chain(top, run) else {
        return false;
    };
    for (_, bytes) in entries.iter().rev() {
        let Ok(statement) = serde_json::from_slice::<Statement>(bytes.as_slice()) else {
            continue;
        };
        if statement.predicate.step == adlc_evidence::FEEDBACK_ROUND_STEP {
            continue;
        }
        if statement.predicate.step == "build" {
            return statement
                .predicate
                .evidence
                .iter()
                .any(|entry| entry.name == adlc_evidence::FLAKY_EVIDENCE);
        }
    }
    false
}

struct Chain {
    prior_reviewers: Vec<String>,
    prior_real_second: bool,
    has_approval: bool,
    first_certificate: Option<String>,
}

fn read_chain(top: &Path, run: &str) -> Result<Chain, Refusal> {
    let entries = adlc_evidence::read_chain(top, run)
        .map_err(|e| Refusal::new("evidence", e.message, e.next))?;
    let mut prior_reviewers: Vec<String> = Vec::new();
    let mut prior_real_second = false;
    let mut has_approval = false;
    let mut first_certificate = None;
    for (_commit, bytes) in entries {
        let Ok(statement) = serde_json::from_slice::<Statement>(bytes.as_slice()) else {
            continue;
        };
        if statement.predicate.result != StepResult::Pass {
            continue;
        }
        match statement.predicate.step.as_str() {
            "review" => {
                for reviewer in &statement.predicate.reviewers {
                    if !prior_reviewers.contains(&reviewer.id) {
                        prior_reviewers.push(reviewer.id.clone());
                    }
                }
            }
            "second-opinion"
                if !statement
                    .predicate
                    .missing_capabilities
                    .iter()
                    .any(|value| value == "round-scoped") =>
            {
                prior_real_second = true;
            }
            "plan-approval" => has_approval = true,
            "certificate" => {
                if first_certificate.is_none()
                    && let Some(subject) = statement
                        .subject
                        .iter()
                        .find(|subject| subject.name == "change")
                {
                    first_certificate = Some(subject.digest.git_commit.clone());
                }
            }
            _ => {}
        }
    }
    prior_reviewers.sort();
    Ok(Chain {
        prior_reviewers,
        prior_real_second,
        has_approval,
        first_certificate,
    })
}

/// Whether the builder changed the approved plan in an open feedback round.
pub(crate) fn plan_changed_in_round(
    top: &Path,
    dir: &Path,
    run: &str,
    open: usize,
    eval: Option<&crate::eval::EvalMode>,
) -> bool {
    let Some(round) = active_round(dir, open) else {
        return false;
    };
    if round["build"].as_u64() != Some(open as u64) {
        return false;
    }
    let Ok(chain) = read_chain(top, run) else {
        return false;
    };
    if !chain.has_approval {
        return false;
    }
    matches!(crate::planning::has_approval_for(top, run, eval), Ok(false))
}

/// The files that a diff changes, including the source path of a rename.
fn changed_paths(diff: &adlc_signals::Diff) -> Vec<String> {
    let mut paths: Vec<String> = diff
        .files
        .iter()
        .flat_map(|change| {
            std::iter::once(change.path.clone())
                .chain(change.status.renamed_from().map(str::to_owned))
        })
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

/// Whether a path is a manifest or lock file whose change the core cannot bound.
fn manifest_or_config(path: &str) -> bool {
    path == ".adlc/config.json"
        || path.ends_with("/.adlc/config.json")
        || matches!(
            path.rsplit('/').next().unwrap_or(path),
            "Cargo.toml"
                | "Cargo.lock"
                | "package.json"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "go.mod"
                | "go.sum"
                | "Gemfile.lock"
                | "poetry.lock"
                | "requirements.txt"
        )
}

/// The carried review lenses of a round. Each carried risk adds its reviewers and kind.
fn carried_from_review(
    dir: &Path,
    round_paths: &[String],
    kinds: &mut Vec<String>,
    reviewers: &mut Vec<String>,
) {
    let Ok(Some(review)) = adlc_review::state::load_kind(dir, adlc_review::step::Kind::Review)
    else {
        return;
    };
    // A path that a review fix changed carries the reviewers of that review.
    let fixed = review
        .fixed_paths
        .iter()
        .any(|path| round_paths.iter().any(|round| round == path))
        || review.history.iter().chain(&review.results).any(|result| {
            result
                .findings
                .iter()
                .any(|finding| round_paths.iter().any(|path| path == &finding.path))
        });
    if fixed {
        kinds.push("review-fix".into());
        for id in &review.reviewers {
            if !reviewers.contains(id) {
                reviewers.push(id.clone());
            }
        }
        for choice in &review.chosen {
            if !reviewers.contains(&choice.reviewer) {
                reviewers.push(choice.reviewer.clone());
            }
        }
    }
    for result in review.history.iter().chain(&review.results) {
        for finding in &result.findings {
            if !round_paths.iter().any(|path| path == &finding.path) {
                continue;
            }
            let confirmed = review.verdicts.iter().any(|verdict| {
                verdict.id == finding.id
                    && verdict.verdict == adlc_review::verify::Verdict::Confirmed
            });
            if confirmed {
                if !kinds.contains(&"confirmed-finding".to_string()) {
                    kinds.push("confirmed-finding".into());
                }
                if !reviewers.contains(&result.id) {
                    reviewers.push(result.id.clone());
                }
            }
        }
    }
    for entry in &review.unfixed {
        if entry.is_design_change() && round_paths.iter().any(|path| path == &entry.finding.path) {
            if !kinds.contains(&"confirmed-finding".to_string()) {
                kinds.push("confirmed-finding".into());
            }
            if !reviewers.contains(&entry.finding.reviewer) {
                reviewers.push(entry.finding.reviewer.clone());
            }
        }
    }
}

/// Whether an Appendix check failed in this round's build, from the log entries after the
/// round opened.
fn appendix_failed_this_round(dir: &Path, round: u64) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("log.jsonl")) else {
        return false;
    };
    let mut started = false;
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["event"] == "feedback-round" && entry["round"].as_u64() == Some(round) {
            started = true;
            continue;
        }
        if started && entry["cause"] == "check-failed" {
            return true;
        }
    }
    false
}

/// The current feedback round's scope, or `None` when no feedback round is open at `open`.
/// A scope that cannot be bounded runs at pull-request scope with the reason recorded.
pub(crate) fn current(top: &Path, dir: &Path, run: &str, open: usize) -> Option<Scope> {
    let round = active_round(dir, open)?;
    let round_number = round["round"].as_u64().unwrap_or(0);
    let subject = adlc_evidence::subject(top, "HEAD", None).ok()?;
    let tree = subject.git_tree.clone();
    if let Some(scope) = read_scope(dir)
        && scope.round == round_number
        && scope.tree == tree
    {
        return Some(scope);
    }
    let scope = compute(top, dir, run, &round, round_number, &tree);
    let _ = save_scope(dir, &scope);
    log_scope(dir, &scope);
    Some(scope)
}

fn read_scope(dir: &Path) -> Option<Scope> {
    let bytes = std::fs::read(dir.join(SCOPE_FILE)).ok()?;
    let scope: Scope = serde_json::from_slice(&bytes).ok()?;
    (scope.schema == SCOPE_SCHEMA).then_some(scope)
}

fn save_scope(dir: &Path, scope: &Scope) -> Result<(), std::io::Error> {
    let bytes = serde_json::to_vec_pretty(scope).map_err(std::io::Error::other)?;
    std::fs::write(dir.join(SCOPE_FILE), bytes)
}

fn log_scope(dir: &Path, scope: &Scope) {
    let event = json!({
        "ts": crate::engine::now_millis(),
        "event": "round-scope",
        "round": scope.round,
        "baseline": scope.baseline,
        "full": scope.full,
        "size": scope.work.size,
        "signals": scope.signals,
        "carried": scope.carried,
        "reviewers": scope.work.reviewers,
        "secondOpinion": scope.work.second_opinion,
        "steps": scope.work.steps,
    });
    let _ = state::append_log(dir, &event);
    for id in &scope.work.unexplained {
        let _ = state::append_log(
            dir,
            &json!({
                "ts": crate::engine::now_millis(),
                "event": "unexplained-step",
                "round": scope.round,
                "step": id,
            }),
        );
    }
}

fn compute(
    top: &Path,
    dir: &Path,
    run: &str,
    round: &Value,
    round_number: u64,
    tree: &str,
) -> Scope {
    let fallback = |reason: &str,
                    baseline: &str,
                    chain: Option<&Chain>,
                    run_signals: Option<&crate::signals::RunSignals>| {
        let signals = run_signals
            .map(|signals| signals.signals.clone())
            .unwrap_or_default();
        let prior: Vec<String> = chain
            .map(|chain| chain.prior_reviewers.clone())
            .unwrap_or_default();
        let carried: Vec<String> = prior.clone();
        let carried_signals = SignalSet::default();
        let available = available();
        let refs: Vec<&str> = available.to_vec();
        let held = held_steps(dir);
        let work = adlc_signals::steps::round_work(
            &held,
            &signals,
            &carried_signals,
            &carried,
            &signals,
            false,
            &refs,
            &prior,
            chain.is_some_and(|chain| chain.prior_real_second),
            &[],
        );
        Scope {
            schema: SCOPE_SCHEMA.into(),
            round: round_number,
            tree: tree.into(),
            baseline: baseline.into(),
            full: Some(reason.into()),
            signals: signals.ids(),
            carried: vec!["full".into()],
            work,
        }
    };
    let run_signals = crate::signals::load(dir).ok().flatten();
    let Some((baseline, replay)) = baseline_of(round) else {
        return fallback("baseline-missing", "", None, run_signals.as_ref());
    };
    let chain = read_chain(top, run).ok();
    let Some(run_signals) = run_signals.as_ref() else {
        return fallback("scope-unreadable", &baseline, chain.as_ref(), None);
    };
    let Some(base_commit) = round.get("base").and_then(Value::as_str) else {
        return fallback(
            "baseline-missing",
            &baseline,
            chain.as_ref(),
            Some(run_signals),
        );
    };
    if !crate::signals::is_ancestor(top, base_commit, "HEAD").unwrap_or(false) {
        return fallback(
            "baseline-not-ancestor",
            &baseline,
            chain.as_ref(),
            Some(run_signals),
        );
    }
    if replay && !is_tree(top, &baseline) {
        return fallback(
            "baseline-missing",
            &baseline,
            chain.as_ref(),
            Some(run_signals),
        );
    }
    if previous_build_was_flaky(top, run) {
        return fallback(
            "flaky-baseline",
            &baseline,
            chain.as_ref(),
            Some(run_signals),
        );
    }
    let base = run_signals.base.as_deref();
    let rules = match crate::signals::base_rules(top, base) {
        Ok(rules) => rules,
        Err(_) => {
            return fallback(
                "scope-unreadable",
                &baseline,
                chain.as_ref(),
                Some(run_signals),
            );
        }
    };
    let mut diff = match adlc_signals::diff_between_renames(top, &baseline, "HEAD") {
        Ok(diff) => diff,
        Err(_) => {
            return fallback(
                "scope-unreadable",
                &baseline,
                chain.as_ref(),
                Some(run_signals),
            );
        }
    };
    if let Some(base) = base {
        adlc_signals::mark_generated(top, base, &mut diff);
    }
    let manifests = base.and_then(|base| adlc_signals::manifests(top, base, &diff));
    let paths = changed_paths(&diff);
    if paths.iter().any(|path| manifest_or_config(path)) {
        return fallback("unbounded", &baseline, chain.as_ref(), Some(run_signals));
    }
    let mut round_signals = SignalSet::default();
    let outcome = adlc_signals::diff_rules(&diff, &rules);
    if !outcome.undecided.is_empty() {
        return fallback("unbounded", &baseline, chain.as_ref(), Some(run_signals));
    }
    round_signals.merge(outcome.raised);
    if let Ok(raised) = crate::signals::wide_signal(top, base, &diff, &rules)
        && !raised.is_empty()
        && !round_signals
            .iter()
            .any(|signal| signal.id == SignalId::WideChange)
    {
        round_signals.merge(raised);
    }
    // The wide-change limits come from the whole change since the first certificate.
    if let Some(first) = chain
        .as_ref()
        .and_then(|chain| chain.first_certificate.clone())
        && let Ok(mut cumulative) = adlc_signals::diff_between_renames(top, &first, "HEAD")
    {
        if let Some(base) = base {
            adlc_signals::mark_generated(top, base, &mut cumulative);
        }
        if let Ok(raised) = crate::signals::wide_signal(top, base, &cumulative, &rules) {
            let has_wide = round_signals
                .iter()
                .any(|signal| signal.id == SignalId::WideChange);
            if !has_wide
                && raised
                    .iter()
                    .any(|signal| signal.id == SignalId::WideChange)
            {
                round_signals.merge(
                    raised
                        .into_iter()
                        .filter(|signal| signal.id == SignalId::WideChange),
                );
            }
        }
    }
    let practices = crate::signals::practices::rules_at(top, base);
    let found = adlc_signals::practice::at_diff(&practices, &diff);
    if !found.undecided.is_empty() {
        return fallback("unbounded", &baseline, chain.as_ref(), Some(run_signals));
    }
    round_signals.merge_practice(found.raised);
    // The signal rules of the run base also apply to practices that name signals.
    let present: Vec<(String, Source)> = round_signals
        .ids()
        .into_iter()
        .map(|id| (id, Source::Diff))
        .collect();
    let from_signals = adlc_signals::practice::from_signals(&practices, &present);
    round_signals.merge_practice(from_signals);

    let test_files = TestFiles::of_run(top, dir).ok();
    let packs = adlc_packs::manifest::builtin().ok();
    let is_test = |path: &str| {
        test_files.as_ref().is_some_and(|tests| tests.is_test(path))
            || packs
                .as_ref()
                .is_some_and(|packs| packs.iter().any(|pack| pack.is_test(path)))
    };
    let bounded = adlc_signals::steps::bounded_diff(&diff, &rules, &is_test, manifests.as_ref());

    let mut carried_kinds: Vec<String> = Vec::new();
    let mut carried_reviewers: Vec<String> = Vec::new();
    if paths.iter().any(|path| is_test(path)) {
        carried_kinds.push("frozen-test".into());
        if !carried_reviewers.contains(&"tests".to_string()) {
            carried_reviewers.push("tests".into());
        }
    }
    carried_from_review(dir, &paths, &mut carried_kinds, &mut carried_reviewers);
    if appendix_failed_this_round(dir, round_number) {
        carried_kinds.push("appendix-check".into());
        if !carried_reviewers.contains(&"spec-diff".to_string()) {
            carried_reviewers.push("spec-diff".into());
        }
    }
    carried_reviewers.sort();
    carried_kinds.sort();
    carried_kinds.dedup();
    let carried_signals = SignalSet::default();
    let prior_reviewers = chain
        .as_ref()
        .map(|chain| chain.prior_reviewers.clone())
        .unwrap_or_default();
    let prior_real_second = chain.as_ref().is_some_and(|chain| chain.prior_real_second);
    let head_commit = adlc_evidence::subject(top, "HEAD", None)
        .map(|subject| subject.git_commit)
        .unwrap_or_default();
    let fix_reviewers = adlc_review::choose::for_fix(
        top,
        base.unwrap_or(&baseline),
        &baseline,
        tree,
        &head_commit,
    )
    .unwrap_or_default();
    let available = available();
    let refs: Vec<&str> = available.to_vec();
    let held = held_steps(dir);
    let work = adlc_signals::steps::round_work(
        &held,
        &round_signals,
        &carried_signals,
        &carried_reviewers,
        &run_signals.signals,
        bounded,
        &refs,
        &prior_reviewers,
        prior_real_second,
        &fix_reviewers,
    );
    Scope {
        schema: SCOPE_SCHEMA.into(),
        round: round_number,
        tree: tree.into(),
        baseline,
        full: None,
        signals: round_signals.ids(),
        carried: carried_kinds,
        work,
    }
}

fn available() -> Vec<&'static str> {
    let mut available: Vec<&'static str> = adlc_signals::steps::ORDER.to_vec();
    available.extend(adlc_signals::steps::TAIL.iter().copied());
    available
}

/// The repeatable steps that the run's schedule held, in the order of a round.
fn held_steps(dir: &Path) -> Vec<String> {
    let Ok(Some(run)) = crate::signals::load(dir) else {
        return Vec::new();
    };
    adlc_signals::steps::round(&run.derived.steps, |id| available().contains(&id), |_| true)
}

/// The cost line that the owner sees when a round does more than a new run of the same change
/// would: an extra reviewer or step with its reason. `None` when the round runs only its own
/// change.
pub(crate) fn cost_line(dir: &Path) -> Option<String> {
    let scope = read_scope(dir)?;
    if scope.full.is_some() {
        return None;
    }
    let extra: Vec<String> = scope
        .work
        .steps
        .iter()
        .filter(|step| step.reason == "carried" || step.reason == "unexplained")
        .map(|step| match step.id.as_str() {
            "second-opinion" => "a second opinion".to_owned(),
            id => format!("`{id}`"),
        })
        .collect();
    if extra.is_empty() {
        return None;
    }
    Some(format!("This round also runs {}.", extra.join(", ")))
}
