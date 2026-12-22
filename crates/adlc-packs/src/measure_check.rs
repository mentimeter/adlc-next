//! The check that the pull request gate repeats on a signed measurement (contract §10,
//! "Practices at the gate").
//!
//! The core signs the record of a measurement and each result file by digest. The gate takes
//! the thresholds from the base pack, the targets from the change and the records, and the
//! counts from the result files, and computes the verdict again. A record that says otherwise
//! was not made by the rules of the base. The check is pure: no command, no model, no clock.
use crate::external::Measure;
use crate::measure_judgment::decide;
use crate::measure_run::{Changes, judged_candidates, raised_by, run_targets};
use crate::measure_verdict::{Trial, verdict};
use adlc_evidence::measure::{BaseMode, Measurement};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// What the gate knows about a measurement that the record claims.
pub struct Facts<'a> {
    /// The `measure` section of the practice in the base pack.
    pub measure: &'a Measure,
    /// The record `adlc.measure/1` of the statement.
    pub record: &'a Value,
    /// The paths that differ between the record's base and head commits.
    pub changed: &'a Changes,
    /// The targets of the `create` records, and of the `reuse` and `update` records.
    pub added: &'a BTreeSet<String>,
    pub extra: &'a BTreeSet<String>,
    /// The result files, by side and trial number. The caller checked their digests.
    pub results: &'a BTreeMap<(String, usize), Vec<u8>>,
    /// The stored replies of the judgments, by entry index. The caller checked their digests.
    pub replies: &'a BTreeMap<usize, String>,
    /// The Git object id of a path at the record's tree.
    pub blob: &'a dyn Fn(&str) -> Option<String>,
}

fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    value?
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

/// The targets that the record says a judgment dropped, when the base pack and the stored
/// replies allow each drop. A drop is allowed when its target is a candidate of a `judge` entry
/// of the base pack, it has a reason, its blob is the file's blob at the record's tree, and the
/// stored reply of the entry, checked again with the rules of [`decide`], drops that target.
fn dropped_targets(facts: &Facts<'_>, full: &[String]) -> Result<BTreeSet<String>, String> {
    let items = match facts.record.get("dropped") {
        None | Some(Value::Null) => return Ok(BTreeSet::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err("the record's `dropped` is not a list".into()),
    };
    let judged = judged_candidates(facts.measure, facts.changed, facts.added, facts.extra);
    let mut dropped = BTreeSet::new();
    let mut by_entry: BTreeMap<usize, BTreeMap<String, String>> = BTreeMap::new();
    for item in items {
        let (Some(target), Some(entry), Some(reason), Some(blob)) = (
            item["target"].as_str(),
            item["entry"].as_u64().and_then(|n| usize::try_from(n).ok()),
            item["reason"].as_str(),
            item["blob"].as_str(),
        ) else {
            return Err("an item of the record's `dropped` is not valid".into());
        };
        judged
            .iter()
            .find(|judged| judged.entry == entry)
            .filter(|judged| judged.targets.iter().any(|candidate| candidate == target))
            .ok_or_else(|| {
                format!("the record drops `{target}`, which is not a candidate of a `judge` entry of the base pack")
            })?;
        if !full.iter().any(|known| known == target) {
            return Err(format!(
                "the record drops `{target}`, which is not a target"
            ));
        }
        if reason.trim().is_empty() {
            return Err(format!("the record drops `{target}` with no reason"));
        }
        if (facts.blob)(target).as_deref() != Some(blob) {
            return Err(format!(
                "the record drops `{target}` for a file that is not the file of the measured tree"
            ));
        }
        if !dropped.insert(target.to_owned()) {
            return Err(format!("the record drops `{target}` twice"));
        }
        by_entry
            .entry(entry)
            .or_default()
            .insert(target.to_owned(), reason.to_owned());
    }
    for (entry, targets) in by_entry {
        let candidates = judged
            .iter()
            .find(|judged| judged.entry == entry)
            .map(|judged| judged.targets.as_slice())
            .unwrap_or_default();
        let reply = facts.replies.get(&entry).ok_or_else(|| {
            format!("the record drops targets of entry {entry} with no stored reply")
        })?;
        let given: BTreeMap<String, String> =
            decide(candidates, reply).dropped.into_iter().collect();
        if given.keys().ne(targets.keys()) {
            let names =
                |map: &BTreeMap<String, String>| map.keys().cloned().collect::<Vec<_>>().join(", ");
            return Err(format!(
                "the stored reply of entry {entry} drops [{}], and the record drops [{}]",
                names(&given),
                names(&targets)
            ));
        }
        if let Some((target, reason)) = targets
            .iter()
            .find(|(target, reason)| given[*target] != **reason)
        {
            return Err(format!(
                "the stored reply of entry {entry} gives `{}` as the reason to drop `{target}`, and the record says `{reason}`",
                given[target]
            ));
        }
    }
    Ok(dropped)
}

/// The owner's choice that leaves out targets outside the approved plan.
pub const SKIP_CHOICE: &str = "skip them";

/// The targets that the record says the owner skipped, when each skip is allowed. A skip is
/// allowed when a `measure.targets` entry of the base pack gives the target for the change, no
/// record of the plan gives it, a judgment does not drop it, each file that the record names
/// raises it, and the choice is the owner's `skip them`.
fn skipped_targets(
    facts: &Facts<'_>,
    full: &[String],
    dropped: &BTreeSet<String>,
) -> Result<BTreeSet<String>, String> {
    let items = match facts.record.get("skipped") {
        None | Some(Value::Null) => return Ok(BTreeSet::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err("the record's `skipped` is not a list".into()),
    };
    let raised = raised_by(facts.measure, facts.changed);
    let mut skipped = BTreeSet::new();
    for item in items {
        let (Some(target), Some(files), Some(choice)) = (
            item["target"].as_str(),
            strings(item.get("files")),
            item["choice"].as_str(),
        ) else {
            return Err("an item of the record's `skipped` is not valid".into());
        };
        if choice != SKIP_CHOICE {
            return Err(format!(
                "the record skips `{target}` with the choice `{choice}`, and only `{SKIP_CHOICE}` skips a target"
            ));
        }
        if !full.iter().any(|known| known == target) {
            return Err(format!(
                "the record skips `{target}`, which is not a target"
            ));
        }
        if facts.added.contains(target) || facts.extra.contains(target) {
            return Err(format!(
                "the record skips `{target}`, which a record of the plan gives"
            ));
        }
        if dropped.contains(target) {
            return Err(format!(
                "the record skips `{target}`, which a judgment also drops"
            ));
        }
        let raisers = raised.get(target).cloned().unwrap_or_default();
        if files.is_empty() || files.iter().any(|file| !raisers.contains(file)) {
            return Err(format!(
                "the record skips `{target}` for files that do not raise it"
            ));
        }
        if !skipped.insert(target.to_owned()) {
            return Err(format!("the record skips `{target}` twice"));
        }
    }
    Ok(skipped)
}

/// `Ok` when the record is what the base pack's rules give for this change. `Err` names the
/// difference, for the gate's finding.
pub fn check(facts: &Facts<'_>) -> Result<(), String> {
    let full = run_targets(facts.measure, facts.changed, facts.added, facts.extra);
    let dropped = dropped_targets(facts, &full)?;
    let skipped = skipped_targets(facts, &full, &dropped)?;
    let targets: Vec<String> = full
        .iter()
        .filter(|target| !dropped.contains(*target) && !skipped.contains(*target))
        .cloned()
        .collect();
    let mut recorded = strings(facts.record.get("targets")).ok_or("the record has no `targets`")?;
    recorded.sort();
    if recorded != targets {
        return Err(format!(
            "the record measured the targets [{}], and the base pack and the records give [{}] after the dropped and skipped targets",
            recorded.join(", "),
            targets.join(", ")
        ));
    }
    let said = facts
        .record
        .get("verdict")
        .and_then(Value::as_str)
        .ok_or("the record has no `verdict`")?;
    if targets.is_empty() {
        return if said == "pass" {
            Ok(())
        } else {
            Err(format!(
                "the change gives no target, and the record says `{said}`"
            ))
        };
    }
    let rules = &facts.measure.rules;
    let most = rules.trials.first + rules.trials.on_fail;
    if let Some((side, trial)) = facts
        .results
        .keys()
        .find(|(_, trial)| *trial == 0 || *trial as u64 > most)
    {
        return Err(format!(
            "the record has a result file of trial {trial}, side {side}, and the base pack allows trials 1 to {most}"
        ));
    }
    let last = facts
        .results
        .keys()
        .map(|(_, trial)| *trial)
        .max()
        .unwrap_or(0);
    let side = |name: &str, trial: usize| -> Result<Measurement, String> {
        let bytes = facts
            .results
            .get(&(name.to_owned(), trial))
            .ok_or_else(|| {
                format!("the record has no result file for trial {trial}, side {name}")
            })?;
        let text = std::str::from_utf8(bytes)
            .map_err(|_| format!("the result file of trial {trial}, side {name} is not UTF-8"))?;
        Measurement::parse(text)
    };
    let trials: Vec<Trial> = (1..=last)
        .map(|trial| Trial {
            base: if rules.base == BaseMode::Overlay {
                side("base", trial)
            } else {
                Err("The practice has no base side".into())
            },
            head: side("head", trial),
        })
        .collect();
    let got = verdict(rules, &targets, facts.added, &trials);
    if got.outcome.as_str() != said {
        let reasons: Vec<String> = got
            .reasons()
            .map(|line| format!("{}: {}", line.subject, line.detail))
            .collect();
        return Err(format!(
            "the result files give `{}`, and the record says `{said}`{}",
            got.outcome.as_str(),
            if reasons.is_empty() {
                String::new()
            } else {
                format!(" ({})", reasons.join("; "))
            }
        ));
    }
    Ok(())
}
