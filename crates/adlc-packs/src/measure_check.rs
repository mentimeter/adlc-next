//! The check that the pull request gate repeats on a signed measurement (contract §10,
//! "Practices at the gate").
//!
//! The core signs the record of a measurement and each result file by digest. The gate takes
//! the thresholds from the base pack, the targets from the change and the records, and the
//! counts from the result files, and computes the verdict again. A record that says otherwise
//! was not made by the rules of the base. The check is pure: no command, no model, no clock.
use crate::external::Measure;
use crate::measure_run::{Changes, run_targets};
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
}

fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    value?
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

/// `Ok` when the record is what the base pack's rules give for this change. `Err` names the
/// difference, for the gate's finding.
pub fn check(facts: &Facts<'_>) -> Result<(), String> {
    let targets = run_targets(facts.measure, facts.changed, facts.added, facts.extra);
    let mut recorded = strings(facts.record.get("targets")).ok_or("the record has no `targets`")?;
    recorded.sort();
    if recorded != targets {
        return Err(format!(
            "the record measured the targets [{}], and the base pack and the records give [{}]",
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
