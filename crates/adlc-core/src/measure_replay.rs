//! `adlc-next measure replay`: apply other thresholds to the stored measurements of past runs
//! (contract §7.1, "Measurement replay: `adlc-next measure replay`").
//!
//! The result files of each `measure` statement are on the run's evidence ref, in this clone.
//! The verdict is the pure function of [`adlc_packs::measure_verdict`], so a replay needs no
//! command and no model, and it signs and stores nothing.

use adlc_evidence::measure::{Measurement, Rules};
use adlc_evidence::{EvidenceRef, Statement};
use adlc_packs::measure_verdict::{Outcome, Trial, verdict};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The newest runs that a replay reads when `--last` is absent.
pub const DEFAULT_LAST: usize = 20;
/// The evidence name of a record starts with this.
const RECORD_PREFIX: &str = "measure/";

/// One stored measurement: the latest `measure` statement of a practice in one run.
#[derive(Debug, Clone)]
pub(crate) struct Stored {
    pub run: String,
    /// `<pack id>/<practice id>`.
    pub practice: String,
    pub targets: Vec<String>,
    pub added: BTreeSet<String>,
    pub trials: Vec<Trial>,
}

/// What `gather` could not use, by cause.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Skipped {
    /// A chain that cannot be read.
    pub chains: usize,
    /// A statement whose record or result files this clone does not hold.
    pub evidence: usize,
    /// A statement that measured nothing: no target, so no result file.
    pub nothing: usize,
}

/// One verdict that the other thresholds change.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Flip {
    pub run: String,
    pub practice: String,
    pub from: Outcome,
    pub to: Outcome,
    /// The first reason of the new verdict, or of the old one when the new one is a pass.
    pub reason: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Replayed {
    /// The stored measurements that were compared.
    pub compared: usize,
    pub flips: Vec<Flip>,
    /// Measurements of a practice that the working tree's pack lacks.
    pub unknown: usize,
}

fn read_json(top: &Path, run: &str, entry: &EvidenceRef) -> Option<Vec<u8>> {
    adlc_evidence::read_evidence(top, run, entry).ok().flatten()
}

/// The newest `last` stored measurements in the local `refs/adlc/cert/*` chains, newest first.
/// Only the latest statement of a practice after the last `base-move` of a run counts.
pub(crate) fn gather(top: &Path, last: usize) -> Result<(Vec<Stored>, Skipped), String> {
    let listing = crate::git::git(
        top,
        &[
            "for-each-ref",
            "--format=%(refname:strip=3)",
            "refs/adlc/cert/",
        ],
    )
    .map_err(|e| format!("{} {}", e.message, e.next))?;
    let mut skipped = Skipped::default();
    let mut found: Vec<(String, String, Statement)> = Vec::new();
    for run in listing.lines().filter(|line| !line.is_empty()) {
        let Ok(chain) = adlc_evidence::read_chain(top, run) else {
            skipped.chains += 1;
            continue;
        };
        let statements: Option<Vec<Statement>> = chain
            .iter()
            .map(|(_, bytes)| serde_json::from_slice(bytes).ok())
            .collect();
        let Some(statements) = statements else {
            skipped.chains += 1;
            continue;
        };
        let start =
            adlc_evidence::after_base_move(statements.iter().map(|s| s.predicate.step.as_str()));
        let mut latest: BTreeMap<String, Statement> = BTreeMap::new();
        for statement in statements.into_iter().skip(start) {
            if statement.predicate.step != "measure" {
                continue;
            }
            let Some(name) = statement
                .predicate
                .evidence
                .iter()
                .find(|entry| entry.name.starts_with(RECORD_PREFIX))
                .and_then(|entry| entry.name.strip_prefix(RECORD_PREFIX))
            else {
                continue;
            };
            latest.insert(name.to_owned(), statement);
        }
        found.extend(
            latest
                .into_iter()
                .map(|(practice, statement)| (run.to_owned(), practice, statement)),
        );
    }
    let window = newest_runs(
        found
            .iter()
            .map(|(run, _, statement)| (run.as_str(), statement.predicate.time.as_str())),
        last,
    );
    found.retain(|(run, _, _)| window.contains(run));
    found.sort_by(|a, b| {
        b.2.predicate
            .time
            .cmp(&a.2.predicate.time)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    let mut out = Vec::new();
    for (run, practice, statement) in found {
        let record_name = format!("{RECORD_PREFIX}{practice}");
        let record = statement
            .predicate
            .evidence
            .iter()
            .find(|entry| entry.name == record_name)
            .and_then(|entry| read_json(top, &run, entry))
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        let Some(record) = record else {
            skipped.evidence += 1;
            continue;
        };
        let strings = |key: &str| -> Option<Vec<String>> {
            record
                .get(key)?
                .as_array()?
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect()
        };
        let Some(targets) = strings("targets") else {
            skipped.evidence += 1;
            continue;
        };
        let results = record["results"].as_array().cloned().unwrap_or_default();
        if results.is_empty() {
            skipped.nothing += 1;
            continue;
        }
        // An older record has no `added`: its added targets read as none.
        let added: BTreeSet<String> = strings("added").unwrap_or_default().into_iter().collect();
        let last_trial = results
            .iter()
            .filter_map(|entry| entry["trial"].as_u64())
            .max()
            .unwrap_or(0);
        // Every result file that the record lists must be in the statement, on the evidence
        // ref of this clone, with the stored digest, and a valid measurement. One that is not
        // makes the whole measurement unusable: it is skipped, never compared as a failed trial.
        let files = result_files(&results, |wanted| {
            statement
                .predicate
                .evidence
                .iter()
                .find(|entry| entry.name == wanted)
                .and_then(|entry| read_json(top, &run, entry))
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .and_then(|text| Measurement::parse(&text).ok())
        });
        let Some(files) = files else {
            skipped.evidence += 1;
            continue;
        };
        let side = |name: &str, trial: u64| -> Result<Measurement, String> {
            files
                .get(&(name.to_owned(), trial))
                .cloned()
                .ok_or_else(|| format!("the {name} side of trial {trial} wrote no result file"))
        };
        let trials: Vec<Trial> = (1..=last_trial)
            .map(|trial| Trial {
                base: side("base", trial),
                head: side("head", trial),
            })
            .collect();
        out.push(Stored {
            run,
            practice,
            targets,
            added,
            trials,
        });
    }
    Ok((out, skipped))
}

/// The runs of the window: the newest `last` of the `(run, time)` pairs, a run by the time of its
/// newest measurement. The run id breaks a tie, so the window is stable.
fn newest_runs<'a>(
    items: impl Iterator<Item = (&'a str, &'a str)>,
    last: usize,
) -> BTreeSet<String> {
    let mut newest: BTreeMap<&str, &str> = BTreeMap::new();
    for (run, time) in items {
        let seen = newest.entry(run).or_default();
        if time > *seen {
            *seen = time;
        }
    }
    let mut runs: Vec<(&str, &str)> = newest.into_iter().collect();
    runs.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    runs.into_iter()
        .take(last)
        .map(|(run, _)| run.to_owned())
        .collect()
}

/// The result files that a record lists, each by `(side, trial)`, read with `load` from the name
/// `measure-result-<side>-<trial>`. `None` when the record lists one that `load` cannot give: the
/// statement lacks it, the clone lacks the blob, the blob does not match its digest, or it is
/// not a valid measurement. The measurement is then unusable as a whole, never a failed trial.
fn result_files(
    results: &[Value],
    load: impl Fn(&str) -> Option<Measurement>,
) -> Option<BTreeMap<(String, u64), Measurement>> {
    let mut files = BTreeMap::new();
    for result in results {
        let (side, trial) = (result["side"].as_str()?, result["trial"].as_u64()?);
        files.insert(
            (side.to_owned(), trial),
            load(&format!("measure-result-{side}-{trial}"))?,
        );
    }
    Some(files)
}

/// Apply `set` to the rules of each stored measurement's practice, and list the verdicts that
/// change. `rules` holds the rules of the working tree's practices by `<pack>/<practice>`.
pub(crate) fn compare(
    stored: &[Stored],
    rules: &BTreeMap<String, Rules>,
    set: &[(String, String)],
) -> Result<Replayed, String> {
    let mut replayed = Replayed::default();
    for item in stored {
        let Some(current) = rules.get(&item.practice) else {
            replayed.unknown += 1;
            continue;
        };
        let mut candidate = current.clone();
        for (key, value) in set {
            candidate.set(key, value)?;
        }
        let before = verdict(current, &item.targets, &item.added, &item.trials);
        let after = verdict(&candidate, &item.targets, &item.added, &item.trials);
        replayed.compared += 1;
        if before.outcome != after.outcome {
            let reason = after
                .reasons()
                .next()
                .or_else(|| before.reasons().next())
                .map(|line| format!("{}: {}", line.subject, line.detail))
                .unwrap_or_default();
            replayed.flips.push(Flip {
                run: item.run.clone(),
                practice: item.practice.clone(),
                from: before.outcome,
                to: after.outcome,
                reason,
            });
        }
    }
    Ok(replayed)
}

/// The text that the verb prints.
pub(crate) fn render(replayed: &Replayed, skipped: &Skipped) -> String {
    let mut moves: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for flip in &replayed.flips {
        *moves
            .entry((flip.from.as_str(), flip.to.as_str()))
            .or_default() += 1;
    }
    let mut text = format!(
        "{} runs · {} unchanged",
        replayed.compared,
        replayed.compared - replayed.flips.len()
    );
    for ((from, to), count) in &moves {
        text.push_str(&format!(" · {count} {from} → {to}"));
    }
    text.push('\n');
    for flip in &replayed.flips {
        text.push_str(&format!(
            "  {}  {}  {} → {}  {}\n",
            flip.run,
            flip.practice,
            flip.from.as_str(),
            flip.to.as_str(),
            flip.reason
        ));
    }
    let notes = [
        (skipped.chains, "a chain that this clone cannot read"),
        (
            skipped.evidence,
            "a measurement whose record or result files this clone lacks",
        ),
        (skipped.nothing, "a measurement that measured nothing"),
        (
            replayed.unknown,
            "a measurement of a practice that the pack no longer has",
        ),
    ];
    for (count, what) in notes {
        if count > 0 {
            text.push_str(&format!("{count} skipped: {what}.\n"));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rules() -> Rules {
        Rules::parse(&json!({
            "base": "overlay",
            "groupBy": ["k"],
            "thresholds": {"existing": {"maxDropPoints": 5}},
            "trials": {"first": 1, "onFail": 0}
        }))
        .unwrap()
    }

    fn side(passed: u64) -> Result<Measurement, String> {
        Measurement::parse(
            &json!({"schema": "adlc.measurement/1", "observations": [
                {"target": "area:a", "labels": {"k": "v"},
                 "passed": passed, "failed": 20 - passed, "skipped": 0, "errored": 0}
            ]})
            .to_string(),
        )
    }

    fn stored(run: &str, head_passed: u64) -> Stored {
        Stored {
            run: run.into(),
            practice: "sample/proof".into(),
            targets: vec!["area:a".into()],
            added: BTreeSet::new(),
            trials: vec![Trial {
                base: side(20),
                head: side(head_passed),
            }],
        }
    }

    #[test]
    fn other_thresholds_flip_the_verdicts_that_they_change() {
        // Three stored runs: a drop of 5 points, no drop, and a drop of 30 points.
        let runs = [stored("T-1", 19), stored("T-2", 20), stored("T-3", 14)];
        let known = BTreeMap::from([("sample/proof".to_owned(), rules())]);
        // (name, --set, the flips as (run, from, to), the line of the summary)
        type Row<'a> = (
            &'a str,
            &'a [(&'a str, &'a str)],
            &'a [(&'a str, &'a str, &'a str)],
            &'a str,
        );
        let rows: &[Row] = &[
            ("the pack's own values", &[], &[], "3 runs · 3 unchanged\n"),
            (
                "tighter",
                &[("existing.maxDropPoints", "3")],
                &[("T-1", "pass", "fail")],
                "3 runs · 2 unchanged · 1 pass → fail\n",
            ),
            (
                "looser",
                &[("existing.maxDropPoints", "30")],
                &[("T-3", "fail", "pass")],
                "3 runs · 2 unchanged · 1 fail → pass\n",
            ),
            (
                "both ways",
                &[("existing.maxDropPoints", "0")],
                &[("T-1", "pass", "fail")],
                "3 runs · 2 unchanged · 1 pass → fail\n",
            ),
        ];
        for (name, set, flips, summary) in rows {
            let set: Vec<(String, String)> = set
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            let got = compare(&runs, &known, &set).unwrap();
            let seen: Vec<(&str, &str, &str)> = got
                .flips
                .iter()
                .map(|f| (f.run.as_str(), f.from.as_str(), f.to.as_str()))
                .collect();
            assert_eq!(&seen, flips, "{name}");
            let text = render(&got, &Skipped::default());
            assert!(text.starts_with(summary), "{name}: {text}");
        }
    }

    #[test]
    fn the_window_is_the_newest_runs_and_each_brings_all_its_practices() {
        // (run, time of one of its measurements). Run B has two practices, the second the newest.
        let items = [
            ("A", "2026-01-01T00:00:00Z"),
            ("B", "2026-01-02T00:00:00Z"),
            ("B", "2026-01-05T00:00:00Z"),
            ("C", "2026-01-03T00:00:00Z"),
            ("D", "2026-01-03T00:00:00Z"),
        ];
        // (name, last, the runs in the window)
        let rows: &[(&str, usize, &[&str])] = &[
            ("one run, by its newest time", 1, &["B"]),
            ("two runs, a tie broken by run id", 2, &["B", "C"]),
            ("all of them", 9, &["A", "B", "C", "D"]),
        ];
        for (name, last, expected) in rows {
            let got = newest_runs(items.iter().copied(), *last);
            let got: Vec<&str> = got.iter().map(String::as_str).collect();
            assert_eq!(&got, expected, "{name}");
        }
    }

    #[test]
    fn a_result_file_that_cannot_be_read_makes_the_measurement_unusable() {
        let results = vec![
            json!({"side": "base", "trial": 1}),
            json!({"side": "head", "trial": 1}),
        ];
        let some = || side(20).ok();
        // (name, the names that load, whether the measurement is usable)
        let rows: &[(&str, &[&str], bool)] = &[
            (
                "both files",
                &["measure-result-base-1", "measure-result-head-1"],
                true,
            ),
            (
                "a missing blob or a digest that differs",
                &["measure-result-head-1"],
                false,
            ),
            ("no file at all", &[], false),
        ];
        for (name, loads, usable) in rows {
            let got = result_files(&results, |wanted| {
                loads.contains(&wanted).then(some).flatten()
            });
            assert_eq!(got.is_some(), *usable, "{name}");
        }
        // A side that the record does not list was never stored: it is not unusable.
        let only_head = vec![json!({"side": "head", "trial": 1})];
        let got = result_files(&only_head, |_| some()).unwrap();
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn a_practice_that_the_pack_lacks_is_counted_and_a_bad_value_is_refused() {
        let runs = [stored("T-1", 19)];
        let none = BTreeMap::new();
        let got = compare(&runs, &none, &[]).unwrap();
        assert_eq!((got.compared, got.unknown), (0, 1));
        assert!(render(&got, &Skipped::default()).contains("1 skipped"));
        let known = BTreeMap::from([("sample/proof".to_owned(), rules())]);
        let bad = [("existing.maxDropPoints".to_owned(), "many".to_owned())];
        assert!(compare(&runs, &known, &bad).is_err());
    }
}
