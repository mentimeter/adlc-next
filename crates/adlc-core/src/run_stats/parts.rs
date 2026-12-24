//! The parts of the `stats` section beside `steps` (contract §7.2, "Run stats"): the retroactive
//! run, the feedback rounds, the outcome of the review findings and the planned scope.

use crate::state::RunState;
use adlc_review::state::{Group, State};
use adlc_review::step::Kind;
use adlc_review::verify::Verdict;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// The log event that opens a feedback round.
pub(super) const FEEDBACK_ROUND_EVENT: &str = "feedback-round";

/// The retroactive run: the full commit count, the intent source and the owner kind.
/// `None` for any other run. A field that state does not hold yet is left out.
pub(super) fn retroactive(st: &RunState) -> Option<Value> {
    let work = st.retroactive.as_ref()?;
    let mut part = Map::new();
    for (key, value) in [
        ("commits", &work["commitCount"]),
        ("intent", &work["intent"]["source"]),
        ("owner", &work["owner"]["kind"]),
    ] {
        if !value.is_null() {
            part.insert(key.into(), value.clone());
        }
    }
    Some(Value::Object(part))
}

/// The kind of a feedback item from its id: `R3` and `S1` are findings, and `review-comment-61`
/// is a `review-comment`.
fn item_kind(id: &str) -> &str {
    let mut letters = id.chars();
    if matches!(letters.next(), Some('R' | 'S'))
        && letters.as_str().chars().all(|c| c.is_ascii_digit())
        && !letters.as_str().is_empty()
    {
        return crate::feedback::FINDING_KIND;
    }
    match id.rsplit_once('-') {
        Some((kind, number)) if number.chars().all(|c| c.is_ascii_digit()) => kind,
        _ => "unknown",
    }
}

/// The core builds that ran the run, in order, from the `core-changed` lines of the log.
/// `current` is the build that takes the section. Each build has `version` and `build`. A
/// build that took over in the run also has `step`, the step that was open, `round`, the
/// feedback round it was in, and `after`, the last refusal or stop of that step before it. A
/// build whose writer has a `commitTime` keeps it.
pub(super) fn cores(entries: &[Value], current: &Value) -> Vec<Value> {
    let build = |writer: &Value| {
        let mut core = json!({"version": writer["version"], "build": writer["build"]});
        if writer["commitTime"].is_i64() {
            core["commitTime"] = writer["commitTime"].clone();
        }
        core
    };
    let mut cores = Vec::new();
    let mut step: Option<&str> = None;
    let mut round = 0;
    let mut after: Option<Value> = None;
    for entry in entries {
        let reply = &entry["reply"];
        if entry["event"] == crate::writer::CHANGED_EVENT {
            if cores.is_empty() {
                cores.push(build(&entry["from"]));
            }
            let mut core = build(&entry["to"]);
            if let Some(step) = step {
                core["step"] = json!(step);
            }
            if round > 0 {
                core["round"] = json!(round);
            }
            if let Some(after) = after.take() {
                core["after"] = after;
            }
            cores.push(core);
        } else if entry["event"] == FEEDBACK_ROUND_EVENT {
            round += 1;
            after = None;
        } else if reply["ok"] == false {
            let mut refusal =
                json!({"refusal": reply["refusal"]["code"].as_str().unwrap_or("unknown")});
            if let Some(cause) = entry["cause"].as_str() {
                refusal["cause"] = json!(cause);
            }
            after = Some(refusal);
        } else if entry["request"]["op"] == "stop" && reply["status"] == "stopped" {
            after = Some(json!({"stopped": true}));
        } else if let Some(name) = reply["step"].as_str()
            && reply["ok"] == true
            && step != Some(name)
        {
            step = Some(name);
            after = None;
        }
    }
    if cores.is_empty() {
        cores.push(build(current));
    }
    cores
}

/// The index of each `feedback-round` line in the log, in order.
pub(super) fn round_starts(entries: &[Value]) -> Vec<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry["event"] == FEEDBACK_ROUND_EVENT)
        .map(|(index, _)| index)
        .collect()
}

/// One entry for each feedback round of the log: its number, source, item counts by kind,
/// adopted commits and steps. `step` turns the log lines of one round into its step list.
pub(super) fn feedback_rounds(
    entries: &[Value],
    step: impl Fn(&[Value]) -> Vec<Value>,
) -> Vec<Value> {
    let starts = round_starts(entries);
    starts
        .iter()
        .enumerate()
        .map(|(n, &start)| {
            let event = &entries[start];
            let end = starts.get(n + 1).copied().unwrap_or(entries.len());
            let mut items = BTreeMap::<&str, u64>::new();
            for id in event["items"].as_array().into_iter().flatten() {
                if let Some(id) = id.as_str() {
                    *items.entry(item_kind(id)).or_default() += 1;
                }
            }
            let mut round = Map::new();
            round.insert("round".into(), event["round"].clone());
            round.insert(
                "source".into(),
                event["source"]
                    .as_str()
                    .map_or(Value::Null, |source| json!(source)),
            );
            round.insert("items".into(), json!(items));
            if let Some(adopted) = event["adopted"].as_u64().filter(|count| *count > 0) {
                round.insert("adopted".into(), json!(adopted));
            }
            let between = &entries[start + 1..end];
            round.insert("steps".into(), json!(step(between)));
            if let Some(scope) = between
                .iter()
                .rev()
                .find(|entry| entry["event"] == "round-scope")
            {
                let mut part = Map::new();
                if let Some(full) = scope["full"].as_str() {
                    part.insert("full".into(), json!(full));
                }
                for key in ["size", "reviewers", "secondOpinion", "carried", "signals"] {
                    if !scope[key].is_null() {
                        part.insert(key.into(), scope[key].clone());
                    }
                }
                round.insert("scope".into(), Value::Object(part));
                let mut extra = BTreeMap::<&str, u64>::new();
                for item in scope["steps"].as_array().into_iter().flatten() {
                    let reason = item["reason"].as_str().unwrap_or_default();
                    if !matches!(reason, "round-scope" | "unexplained") {
                        *extra.entry(reason).or_default() += 1;
                    }
                }
                if !extra.is_empty() {
                    round.insert("extraSteps".into(), json!(extra));
                }
                let unexplained = between
                    .iter()
                    .filter(|entry| entry["event"] == "unexplained-step")
                    .count();
                if unexplained > 0 {
                    round.insert("unexplainedSteps".into(), json!(unexplained));
                }
            }
            Value::Object(round)
        })
        .collect()
}

/// The outcome of one step's review findings, from its saved state: its reviewer rounds, its
/// reverted fixes and, for each reviewer, the findings that it raised and what became of them.
/// A count of zero is left out. A finding that left its group, because a later fix changed it or a
/// feedback round fixed it (`fixed`), counts in no group, as in the run record's lists.
fn review_outcome(kind: Kind, mut state: State, fixed: &[String]) -> Value {
    state.adopt_follow_ups(kind);
    let all: Vec<_> = state.history.iter().chain(&state.results).collect();
    let mut reviewers = BTreeMap::<&str, BTreeMap<&str, u64>>::new();
    for result in &all {
        let counts = reviewers.entry(result.id.as_str()).or_default();
        for finding in &result.findings {
            *counts.entry("raised").or_default() += 1;
            for decision in state.verdicts.iter().filter(|d| d.id == finding.id) {
                let key = match decision.verdict {
                    // A design change is a true finding that the run leaves for the owner.
                    Verdict::Confirmed | Verdict::DesignChange => "confirmed",
                    Verdict::Dismissed => "dismissed",
                };
                *counts.entry(key).or_default() += 1;
            }
        }
    }
    for entry in state
        .unfixed
        .iter()
        .filter(|entry| entry.fixed_in.is_none() && !fixed.contains(&entry.id))
    {
        let key = match entry.group {
            Group::NotFixed => "notFixed",
            Group::Disputed => "disputed",
            Group::FollowUp => "followUps",
        };
        for reviewer in entry.finding.reviewers() {
            *reviewers
                .entry(reviewer)
                .or_default()
                .entry(key)
                .or_default() += 1;
        }
    }
    let mut step = Map::new();
    step.insert("step".into(), json!(kind.id()));
    step.insert("rounds".into(), json!(state.round));
    if !state.reverted.is_empty() {
        step.insert("revertedFixes".into(), json!(state.reverted.len()));
    }
    step.insert(
        "reviewers".into(),
        reviewers
            .into_iter()
            .map(|(id, counts)| {
                let mut reviewer = Map::new();
                reviewer.insert("id".into(), json!(id));
                for (key, count) in counts.into_iter().filter(|(_, count)| *count > 0) {
                    reviewer.insert(key.into(), json!(count));
                }
                Value::Object(reviewer)
            })
            .collect(),
    );
    Value::Object(step)
}

/// The outcome of the findings of `review` and then `second-opinion`. A step without a saved
/// state, or with one that cannot be read, has no entry.
pub(super) fn findings(dir: &Path) -> Vec<Value> {
    let fixed = crate::review_findings::fixed(dir);
    [Kind::Review, Kind::SecondOpinion]
        .into_iter()
        .filter_map(|kind| {
            let state = adlc_review::state::load_kind(dir, kind).ok().flatten()?;
            Some(review_outcome(kind, state, &fixed))
        })
        .collect()
}

/// The most unplanned paths that the section lists.
const MAX_UNPLANNED: usize = 20;

/// The changed files and those outside the ticket's `scope`, in `changed` order. `None` when
/// no file changed.
pub(super) fn scope(changed: &[String], planned_scope: &[String], folder: &str) -> Option<Value> {
    if changed.is_empty() {
        return None;
    }
    let unplanned: Vec<&String> = changed
        .iter()
        .filter(|path| !crate::pull_request_step::run_report::planned(path, planned_scope, folder))
        .collect();
    let mut part = Map::new();
    part.insert("changed".into(), json!(changed.len()));
    if !unplanned.is_empty() {
        part.insert("unplanned".into(), json!(unplanned.len()));
        part.insert(
            "unplannedPaths".into(),
            json!(
                unplanned
                    .into_iter()
                    .take(MAX_UNPLANNED)
                    .collect::<Vec<_>>()
            ),
        );
    }
    Some(Value::Object(part))
}

/// The planned scope of the run, from the ticket in the checkout and the changed files since
/// the run base. `None` when either cannot be read.
pub(super) fn read_scope(top: &Path, dir: &Path, st: &RunState) -> Option<Value> {
    let folder = st.folder();
    let base = adlc_packs::changes::base(dir).ok()?;
    let changed = adlc_packs::changes::changed_files(top, &base).ok()?;
    let ticket: Value = std::fs::read(top.join(format!(".adlc/changes/{folder}/ticket.json")))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())?;
    let planned: Vec<String> = ticket["scope"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    scope(&changed, &planned, folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_kinds_and_scope_read_from_their_inputs() {
        for (id, kind) in [
            ("R3", "finding"),
            ("S12", "finding"),
            ("review-comment-61", "review-comment"),
            ("review-7", "review"),
            ("comment-9", "comment"),
            ("check-4", "check"),
            ("status-2", "status"),
            ("R", "unknown"),
            ("Rx1", "unknown"),
        ] {
            assert_eq!(item_kind(id), kind, "{id}");
        }
        let paths = |list: &[&str]| list.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        for (changed, planned, want) in [
            (vec![], vec!["src/**"], Value::Null),
            (
                vec!["src/a.rs", ".adlc/changes/T-1/spec.md"],
                vec!["src/**"],
                json!({"changed": 2}),
            ),
            (
                vec!["src/a.rs", "docs/b.md", "Cargo.toml"],
                vec!["src/"],
                json!({"changed": 3, "unplanned": 2, "unplannedPaths": ["docs/b.md", "Cargo.toml"]}),
            ),
        ] {
            let got = scope(&paths(&changed), &paths(&planned), "T-1").unwrap_or(Value::Null);
            assert_eq!(got, want, "{changed:?}");
        }
    }
}
