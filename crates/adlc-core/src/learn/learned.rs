//! Which recurring clusters have a learning, the certificate notice and the opt-in learn gate,
//! and the recurrence rate per 10 runs (contract §7.1, "Recurring findings" and "Check yield").
//!
//! All of it reads structured fields: fingerprints, the ledger and the base config. It never
//! reads finding text and it calls no model.

use super::propose::{ANY_SCOPE, Form, Learning, learning_id};
use super::{Fingerprint, Kind, Outcome, RunInput, Window, fingerprint_id};
use crate::{git::Repo, refusal::Refusal, state::RunState};
use adlc_review::findings::Severity;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;

/// Runs after a learning before its target is judged.
pub const TARGET_RUNS: usize = 20;

/// The fingerprint ids that the ledger holds a learning for.
pub fn learned_fingerprints(ledger: &[Learning]) -> BTreeSet<String> {
    ledger.iter().map(|l| l.fingerprint.clone()).collect()
}

/// The learning id that covers a cluster, or `None`. A rule covers its own fingerprint. A note
/// covers every review cluster of its category: its fingerprint has the bucket `*`.
pub fn learning_of(cluster: &Value, learned: &BTreeSet<String>) -> Option<String> {
    let id = cluster["id"].as_str()?;
    if learned.contains(id) {
        return Some(learning_id(id));
    }
    if cluster["kind"] != json!(Kind::Review) {
        return None;
    }
    let note = fingerprint_id(Kind::Review, cluster["category"].as_str()?, ANY_SCOPE, None);
    learned.contains(&note).then(|| learning_id(&note))
}

/// Whether the opt-in gate holds a cluster: a review cluster that is high or critical, or
/// that the `security` reviewer found.
pub fn gated(cluster: &Value) -> bool {
    if cluster["kind"] != json!(Kind::Review) {
        return false;
    }
    let severity: Option<Severity> = serde_json::from_value(cluster["severity"].clone()).ok();
    severity >= Some(Severity::High) || cluster["category"] == "security"
}

/// Adds `learning` to each shown cluster of a `learn report` reply, and the `unlearned` count.
pub fn annotate(reply: &mut Value, learned: &BTreeSet<String>) {
    let mut unlearned = 0;
    for cluster in reply["clusters"].as_array_mut().into_iter().flatten() {
        let learning = learning_of(cluster, learned);
        unlearned += usize::from(learning.is_none());
        cluster["learning"] = json!(learning);
    }
    reply["unlearned"] = json!(unlearned);
}

/// The opt-in learn gate of the base config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// The default: the certificate only carries a notice.
    Off,
    /// An unlearned high, critical or security cluster refuses the certificate.
    High,
}

fn bad_config(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "config",
        message,
        "Set learn.gate in .adlc/config.json on the base branch to \"off\" or \"high\", or remove the learn section, then start a new run.",
    )
    .for_owner()
}

/// The `learn.gate` setting of a config file. No file, no `learn` section or no `gate` is
/// `Off`. Any other key or value refuses, so a typing error never turns the gate off.
pub fn gate_setting(config: Option<&[u8]>) -> Result<Gate, Refusal> {
    let Some(bytes) = config else {
        return Ok(Gate::Off);
    };
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| bad_config("The base .adlc/config.json is not valid JSON."))?;
    let Some(learn) = value.get("learn") else {
        return Ok(Gate::Off);
    };
    let learn = learn
        .as_object()
        .ok_or_else(|| bad_config("learn in .adlc/config.json is not an object."))?;
    if let Some(key) = learn
        .keys()
        .find(|key| !["gate", "retire"].contains(&key.as_str()))
    {
        return Err(bad_config(format!(
            "learn.{key} in .adlc/config.json is not a known key."
        )));
    }
    // A bad retire setting refuses here too, so every reader of the learn section agrees.
    super::retire::settings(Some(bytes))?;
    match learn.get("gate").map(Value::as_str) {
        None | Some(Some("off")) => Ok(Gate::Off),
        Some(Some("high")) => Ok(Gate::High),
        _ => Err(bad_config(
            "learn.gate in .adlc/config.json is not \"off\" or \"high\".",
        )),
    }
}

/// The root config of a commit. `learn` is read there only.
pub const ROOT_CONFIG: &str = ".adlc/config.json";

/// Whether a nested config text holds a `learn` section. Text that is not a JSON object holds
/// none here; the readers of nested configs judge it.
pub fn nested_has_learn(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|value| value.get("learn").is_some())
}

/// Refuses when a config below the root of `base` holds a `learn` section: the gate is set
/// at the root only, so a folder can neither turn it on nor off. A tree that cannot be read
/// refuses too, so the check fails closed.
fn no_nested_gate(top: &Path, base: &str) -> Result<(), Refusal> {
    let unreadable = || {
        Refusal::new(
            "base-config-unreadable",
            "Cannot list the run base to find nested .adlc/config.json files.",
            "Fetch the base commit's objects with `git fetch --refetch --no-filter origin`, then call done again.",
        )
    };
    let listing = crate::git::git(top, &["ls-tree", "-r", "-z", "--name-only", base])
        .map_err(|_| unreadable())?;
    let suffix = format!("/{ROOT_CONFIG}");
    for path in listing.split('\0').filter(|path| path.ends_with(&suffix)) {
        let text = super::propose::base_file(top, base, path).map_err(|_| unreadable())?;
        if text.as_deref().is_some_and(nested_has_learn) {
            return Err(Refusal::new(
                "config",
                format!(
                    "{path} holds a learn section. learn.gate is read from the root .adlc/config.json only."
                ),
                format!(
                    "Remove the learn section from {path} on the base branch, set learn.gate in the root .adlc/config.json if you need it, then start a new run."
                ),
            )
            .for_owner());
        }
    }
    Ok(())
}

fn origin_refusal(message: String) -> Refusal {
    Refusal::new(
        "learn-gate",
        message,
        "Fetch the default branch and the run evidence: `git fetch origin` and `git fetch origin '+refs/adlc/*:refs/adlc/*'`, then call done again. If it still refuses, tell the owner.",
    )
    .for_owner()
}

/// Before the gate passes, the local count must read what origin holds:
///
/// - Each certificate and evidence ref that origin lists, other than the run's own, is here
///   with the same object. A missing chain would drop a cluster from the count.
/// - The local default branch commit is origin's, or an ancestor of it. So the ledger is one
///   that merged, not a remote-tracking ref moved by hand.
/// - The default branch holds none of the run's own commits, so the run cannot bring its own
///   ledger line.
fn matches_origin(repo: &Repo, st: &RunState, run_base: Option<&str>) -> Result<(), Refusal> {
    let top = &repo.top;
    let listed = match adlc_evidence::list_remote_learn_refs(top) {
        Ok(Some(listed)) => listed,
        Ok(None) => {
            return Err(origin_refusal(
                "The learn gate cannot check origin: origin did not answer in time.".into(),
            ));
        }
        Err(error) => {
            return Err(origin_refusal(format!(
                "The learn gate cannot list the refs of origin. {}",
                error.message
            )));
        }
    };
    let own = |name: &str| name.rsplit('/').next() == Some(st.run.as_str());
    let mut missing: Vec<&str> = listed
        .refs
        .iter()
        .filter(|(name, _)| !own(name))
        .filter(|(name, oid)| {
            adlc_evidence::resolve_ref(top, name)
                .ok()
                .flatten()
                .as_deref()
                != Some(oid.as_str())
        })
        .map(|(name, _)| name.as_str())
        .collect();
    if !missing.is_empty() {
        let count = missing.len();
        missing.truncate(3);
        return Err(origin_refusal(format!(
            "{count} certificate or evidence ref(s) of origin are missing here or differ, such as {}. The learn gate counts only what origin holds.",
            missing.join(", ")
        )));
    }
    let local = match adlc_evidence::default_base(top) {
        Ok(adlc_evidence::DefaultBase::Found(reference)) => {
            adlc_evidence::resolve_ref(top, reference).ok().flatten()
        }
        _ => None,
    };
    let (Some(local), Some(head)) = (local, listed.head) else {
        return Err(origin_refusal(
            "The learn gate cannot name the default branch commit here and on origin.".into(),
        ));
    };
    let ancestor = |older: &str, newer: &str| {
        crate::git::git_input(
            top,
            &[
                "merge-base",
                "--is-ancestor",
                "--end-of-options",
                older,
                newer,
            ],
            &[],
        )
        .is_ok_and(|out| out.status.success())
    };
    if local != head && !ancestor(&local, &head) {
        return Err(origin_refusal(format!(
            "The local default branch commit {local} is not origin's {head} or an ancestor of it."
        )));
    }
    if let Some(run_base) = run_base {
        let count = |extra: &[&str]| {
            let mut args = vec!["rev-list", "--count", "HEAD", "--not", run_base];
            args.extend_from_slice(extra);
            crate::git::git(top, &args).map(|text| text.trim().to_string())
        };
        let (all, outside) = (count(&[]), count(&[&local]));
        match (all, outside) {
            (Ok(all), Ok(outside)) if all == outside => {}
            (Ok(_), Ok(_)) => {
                return Err(origin_refusal(
                    "The default branch commit holds commits of this run. The learn gate reads the ledger of a default branch without them.".into(),
                ));
            }
            _ => {
                return Err(origin_refusal(
                    "The learn gate cannot compare the run's commits with the default branch."
                        .into(),
                ));
            }
        }
    }
    Ok(())
}

/// The shown clusters of the default window with the learning that covers each.
pub(crate) fn report_clusters(top: &Path, window: Window) -> Result<Value, Refusal> {
    let gathered = super::gather(top, window, &|| super::identity_host(top))?;
    let runs: Vec<RunInput> = gathered.runs.iter().map(|(run, _)| run.clone()).collect();
    let mut reply = super::clusters(&runs);
    let ledger = super::propose::base_ledger(top, &gathered.base)?;
    annotate(&mut reply, &learned_fingerprints(&ledger));
    Ok(reply)
}

fn default_window() -> Window {
    Window {
        days: super::DEFAULT_DAYS,
        runs: super::DEFAULT_RUNS,
        now: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs()),
    }
}

/// The notice text for `count` unlearned clusters.
pub fn notice_text(count: usize) -> String {
    let what = if count == 1 {
        "1 recurring finding cluster has".to_string()
    } else {
        format!("{count} recurring finding clusters have")
    };
    format!(
        "{what} no learning. Run adlc-next learn report to see them, and adlc-next learn propose to draft learnings for a person to review."
    )
}

fn gate_refusal(message: String) -> Refusal {
    Refusal::new(
        "learn-gate",
        message,
        "Tell the owner. learn.gate is on in the base config. The owner merges a learning for each listed cluster (adlc-next learn propose --open-pr), then you call done again. To finish without one, the owner turns learn.gate off and starts a new run.",
    )
    .for_owner()
}

/// The decision at the closing step of a run, before its certificate: the notice to show after
/// the certificate, or the refusal of the opt-in gate. With the gate off, nothing here refuses:
/// a count that cannot be made shows no notice. With the gate on, a count that cannot be made
/// refuses, so the gate fails closed.
pub(crate) fn before_certificate(repo: &Repo, st: &RunState) -> Result<Option<String>, Refusal> {
    if st.eval {
        return Ok(None);
    }
    let base = crate::signals::trusted_run_base(repo, st)?;
    let config = crate::signals::base_config(&repo.top, base.as_deref())?;
    let gate = gate_setting(config.as_deref())?;
    if let Some(base) = base.as_deref() {
        no_nested_gate(&repo.top, base)?;
    }
    let clusters = match report_clusters(&repo.top, default_window()) {
        Ok(reply) => reply,
        Err(_) if gate == Gate::Off => return Ok(None),
        Err(refusal) => {
            return Err(gate_refusal(format!(
                "The learn gate cannot count recurring clusters: {} ({}).",
                refusal.message, refusal.code
            )));
        }
    };
    let unlearned: Vec<&Value> = clusters["clusters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|cluster| cluster["learning"].is_null())
        .collect();
    if gate == Gate::High {
        let held: Vec<&str> = unlearned
            .iter()
            .filter(|cluster| gated(cluster))
            .filter_map(|cluster| cluster["id"].as_str())
            .collect();
        if !held.is_empty() {
            return Err(gate_refusal(format!(
                "{} high-severity or security finding cluster(s) have no learning: {}.",
                held.len(),
                held.join(", ")
            )));
        }
        // The gate passes only on what origin holds, not on local refs that can move.
        matches_origin(repo, st, base.as_deref())?;
    }
    Ok((!unlearned.is_empty()).then(|| notice_text(unlearned.len())))
}

/// Recurring runs per 10 runs, rounded to 2 decimals. `None` without runs.
pub fn per10(recurring: usize, runs: usize) -> Option<f64> {
    (runs > 0).then(|| (recurring as f64 * 1000.0 / runs as f64).round() / 100.0)
}

/// The recurrence of a window: runs with a recurring entry in a shown cluster, per 10 runs.
pub fn recurrence(runs: &[RunInput], shown: &BTreeSet<&str>) -> Value {
    let recurring = runs
        .iter()
        .filter(|run| {
            run.fingerprints
                .iter()
                .any(|fp| fp.outcome.recurs() && shown.contains(fp.id.as_str()))
        })
        .count();
    json!({"runs": runs.len(), "recurringRuns": recurring, "per10": per10(recurring, runs.len())})
}

/// One ledger learning, as the rate reads it.
pub struct Tracked<'a> {
    pub id: &'a str,
    pub form: Form,
    pub fingerprint: &'a str,
    pub category: &'a str,
    pub recurring_runs: usize,
    pub window_runs: usize,
}

impl<'a> From<&'a Learning> for Tracked<'a> {
    fn from(learning: &'a Learning) -> Self {
        Self {
            id: &learning.id,
            form: learning.form,
            fingerprint: &learning.fingerprint,
            category: &learning.category,
            recurring_runs: learning.baseline.recurring_runs,
            window_runs: learning.baseline.window_runs,
        }
    }
}

pub(crate) fn recurs_for(tracked: &Tracked, fp: &Fingerprint) -> bool {
    match tracked.form {
        Form::ReviewRule | Form::LintRule | Form::Skill => {
            fp.outcome.recurs() && fp.id == tracked.fingerprint
        }
        Form::AgentsNote => {
            fp.kind == Kind::Review
                && fp.outcome == Outcome::Confirmed
                && fp.category == tracked.category
        }
    }
}

/// The recurrence of one learning before and after it took effect. `runs` holds each run of
/// the window with whether its certified commit held the learning. The target is met when the
/// rate after, over at least 20 runs, is at most half the rate before.
pub fn progress(tracked: &Tracked, runs: &[(&RunInput, bool)]) -> Value {
    let after: Vec<&RunInput> = runs
        .iter()
        .filter(|(_, held)| *held)
        .map(|(run, _)| *run)
        .collect();
    let recurring = after
        .iter()
        .filter(|run| run.fingerprints.iter().any(|fp| recurs_for(tracked, fp)))
        .count();
    let before = per10(tracked.recurring_runs, tracked.window_runs);
    let rate = per10(recurring, after.len());
    let target_met = match (before, rate) {
        (Some(before), Some(rate)) if after.len() >= TARGET_RUNS => Some(rate * 2.0 <= before),
        _ => None,
    };
    json!({
        "id": tracked.id,
        "form": tracked.form,
        "before": before,
        "afterRuns": after.len(),
        "afterRecurring": recurring,
        "after": rate,
        "targetMet": target_met,
    })
}

/// The learning ids in the ledger of a commit. A ledger that cannot be read holds none.
fn ledger_ids(top: &Path, commit: &str) -> BTreeSet<String> {
    super::propose::base_ledger_text(top, commit)
        .ok()
        .flatten()
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|line| line["id"].as_str().map(str::to_string))
        .collect()
}

/// The `stats` counts of recurring findings: the window counts of `learn report`, the
/// recurrence per 10 runs, and the rate of each ledger learning before and after.
pub(crate) fn stats_findings(top: &Path) -> Value {
    let gathered = match super::gather(top, default_window(), &|| super::identity_host(top)) {
        Ok(gathered) => gathered,
        Err(refusal) => return json!({"unavailable": refusal.code}),
    };
    let ledger = match super::propose::base_ledger(top, &gathered.base) {
        Ok(ledger) => ledger,
        Err(refusal) => return json!({"unavailable": refusal.code}),
    };
    let runs: Vec<RunInput> = gathered.runs.iter().map(|(run, _)| run.clone()).collect();
    let mut clusters = super::clusters(&runs);
    annotate(&mut clusters, &learned_fingerprints(&ledger));
    let shown: BTreeSet<&str> = clusters["clusters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|cluster| cluster["id"].as_str())
        .collect();
    let held: Vec<BTreeSet<String>> = if ledger.is_empty() {
        vec![BTreeSet::new(); gathered.runs.len()]
    } else {
        gathered
            .runs
            .iter()
            .map(|(_, subject)| ledger_ids(top, subject))
            .collect()
    };
    let learnings: Vec<Value> = ledger
        .iter()
        .map(|learning| {
            let pairs: Vec<(&RunInput, bool)> = runs
                .iter()
                .zip(&held)
                .map(|(run, ids)| (run, ids.contains(&learning.id)))
                .collect();
            progress(&Tracked::from(learning), &pairs)
        })
        .collect();
    json!({
        "runs": gathered.counts(),
        "clusters": shown.len(),
        "unlearned": clusters["unlearned"],
        "belowThreshold": clusters["belowThreshold"],
        "noisy": clusters["noisy"].as_array().map_or(0, Vec::len),
        "recurrence": recurrence(&runs, &shown),
        "learnings": learnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fp(category: &str, bucket: &str, outcome: Outcome) -> Fingerprint {
        let kind = if outcome == Outcome::Survived {
            Kind::MutationSurvivor
        } else {
            Kind::Review
        };
        Fingerprint {
            id: fingerprint_id(kind, category, bucket, None),
            kind,
            category: category.into(),
            bucket: bucket.into(),
            check: None,
            outcome,
            severity: (kind == Kind::Review).then_some(Severity::Medium),
            count: 1,
        }
    }

    fn run(n: usize, fingerprints: Vec<Fingerprint>) -> RunInput {
        RunInput {
            ticket: format!("T-{n}"),
            issue: format!("o/r#{n}"),
            certificate: format!("c-{n}"),
            fingerprints,
        }
    }

    #[test]
    fn a_note_covers_every_bucket_of_its_category() {
        let rule = fingerprint_id(Kind::Review, "correctness", "src", None);
        let note = fingerprint_id(Kind::Review, "tests", ANY_SCOPE, None);
        let learned: BTreeSet<String> = [rule.clone(), note.clone()].into();
        let cluster = |category: &str, bucket: &str, kind: Kind| {
            json!({"id": fingerprint_id(kind, category, bucket, None), "kind": kind,
                "category": category})
        };
        assert_eq!(
            learning_of(&cluster("correctness", "src", Kind::Review), &learned),
            Some(learning_id(&rule))
        );
        assert_eq!(
            learning_of(&cluster("correctness", "web", Kind::Review), &learned),
            None
        );
        assert_eq!(
            learning_of(&cluster("tests", "web", Kind::Review), &learned),
            Some(learning_id(&note))
        );
        assert_eq!(
            learning_of(&cluster("tests", "web", Kind::MutationSurvivor), &learned),
            None
        );
    }

    #[test]
    fn the_gate_stays_off_unless_the_config_turns_it_on() {
        assert_eq!(gate_setting(None).unwrap(), Gate::Off);
        assert_eq!(gate_setting(Some(b"{}")).unwrap(), Gate::Off);
        assert_eq!(gate_setting(Some(br#"{"learn":{}}"#)).unwrap(), Gate::Off);
        assert_eq!(
            gate_setting(Some(br#"{"learn":{"gate":"off"}}"#)).unwrap(),
            Gate::Off
        );
        assert_eq!(
            gate_setting(Some(br#"{"learn":{"gate":"high"}}"#)).unwrap(),
            Gate::High
        );
        for bad in [
            r#"{"learn":{"gate":"High"}}"#,
            r#"{"learn":{"gate":true}}"#,
            r#"{"learn":{"gate":null}}"#,
            r#"{"learn":{"gates":"high"}}"#,
            r#"{"learn":"high"}"#,
            "not json",
        ] {
            let refusal = gate_setting(Some(bad.as_bytes())).unwrap_err();
            assert_eq!(refusal.code, "config", "{bad}");
        }
    }

    #[test]
    fn rates_compare_runs_before_and_after_a_learning() {
        let rule = fp("correctness", "src", Outcome::Confirmed);
        let refuted = fp("correctness", "src", Outcome::Refuted);
        let runs: Vec<RunInput> = (0..TARGET_RUNS + 2)
            .map(|n| match n {
                0 | 1 => run(n, vec![rule.clone()]),
                2 => run(n, vec![refuted.clone()]),
                _ => run(n, vec![]),
            })
            .collect();
        let tracked = Tracked {
            id: "learn-x",
            form: Form::ReviewRule,
            fingerprint: &rule.id,
            category: "correctness",
            recurring_runs: 3,
            window_runs: 10,
        };
        // Runs 1 and up held the learning: 1 recurring run in 21.
        let pairs: Vec<(&RunInput, bool)> = runs.iter().map(|r| (r, r.ticket != "T-0")).collect();
        let reply = progress(&tracked, &pairs);
        assert_eq!(reply["before"], json!(3.0));
        assert_eq!(reply["afterRuns"], json!(21));
        assert_eq!(reply["afterRecurring"], json!(1));
        assert_eq!(reply["after"], json!(0.48));
        assert_eq!(reply["targetMet"], json!(true));
        // Fewer than 20 runs after: the target is not judged yet.
        let few: Vec<(&RunInput, bool)> = runs.iter().map(|r| (r, r.ticket == "T-1")).collect();
        assert_eq!(progress(&tracked, &few)["targetMet"], Value::Null);
        assert_eq!(per10(0, 0), None);
        assert_eq!(per10(1, 3), Some(3.33));
    }
}
