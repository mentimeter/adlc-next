//! The parts of the `stats` section beside `steps` (contract §7.2, "Run stats"): the retroactive
//! run, the feedback rounds, the outcome of the review findings and the planned scope.

use crate::state::RunState;
use adlc_review::state::{Group, State};
use adlc_review::step::Kind;
use adlc_review::verify::Verdict;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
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

/// The label of a changed test file that passes on the base and is not proof.
const PASS_ON_BASE_LABEL: &str = "passes on base, not proof";
/// The label of a renamed test file whose tests all moved unchanged and pass at its old
/// path on the base; it counts as `movedNotProof` in the base-test stats.
const MOVED_NOT_PROOF_LABEL: &str = "moved, passes on base, not proof";

/// The base-test counts of a retroactive run (contract §7.2, "Run stats"). `None` when the
/// run is not retroactive or its last passing base-proof evidence has no per-file results.
pub(super) fn base_tests(
    dir: &Path,
    entries: &[Value],
    st: &RunState,
    top: Option<&Path>,
) -> Option<Value> {
    st.retroactive.as_ref()?;
    let proof: Value = std::fs::read(dir.join("base-proof.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())?;
    if proof["schema"] != "adlc.base-proof/1" {
        return None;
    }
    let mut classes = Vec::new();
    if let Ok(Some(state)) = adlc_review::state::load_kind(dir, Kind::Review) {
        for result in state.history.iter().chain(&state.results) {
            if result.id == "tests" {
                classes.extend(result.pass_on_base_classes.iter().cloned());
            }
        }
    }
    let removed = removed_repairs(top, st);
    base_tests_from(&proof, entries, &classes, removed)
}

/// The counts from the base-proof evidence, the log's refused pass-on-base tries, the
/// `tests` reviewer's classes and the removal count. It holds counts only, never paths.
fn base_tests_from(
    proof: &Value,
    entries: &[Value],
    classes: &[adlc_review::pass_on_base::ClassEntry],
    removed: u64,
) -> Option<Value> {
    let results = proof["baseResults"].as_array()?;
    if results.is_empty() && removed == 0 {
        return None;
    }
    let mut counts = BTreeMap::<&'static str, u64>::new();
    for entry in results {
        let category = if entry["label"] == MOVED_NOT_PROOF_LABEL {
            "movedNotProof"
        } else {
            match entry["runBFailure"].as_str() {
                Some("test-failure") => "failsByTestFailure",
                Some("build-failure") => "failsByBuildOrLoad",
                Some(_) => "unknown",
                None => match entry["result"].as_str() {
                    Some("passes") => "passes",
                    Some("fails") => "failsByTestFailure",
                    _ => "notRun",
                },
            }
        };
        *counts.entry(category).or_default() += 1;
    }
    let (had_refusal, refused_paths) = refused_pass_on_base(entries);
    let mut strengthened = 0u64;
    let mut added = 0u64;
    if had_refusal {
        for entry in results {
            if !entry["runBFailure"].is_string() {
                continue;
            }
            let path = entry["path"].as_str().unwrap_or_default();
            if refused_paths.contains(path) {
                strengthened += 1;
            } else {
                added += 1;
            }
        }
    }
    let pass_paths: BTreeSet<&str> = results
        .iter()
        .filter(|entry| {
            entry["label"] == PASS_ON_BASE_LABEL
                || entry["label"] == MOVED_NOT_PROOF_LABEL
                || (entry["runBFailure"].is_null() && entry["result"] == "passes")
        })
        .filter_map(|entry| entry["path"].as_str())
        .collect();
    let mut latest = BTreeMap::<&str, adlc_review::pass_on_base::PassClass>::new();
    for entry in classes {
        if pass_paths.contains(entry.path.as_str()) {
            latest.insert(entry.path.as_str(), entry.class);
        }
    }
    let class_count = |class: adlc_review::pass_on_base::PassClass| {
        latest.values().filter(|value| **value == class).count() as u64
    };
    let mut part = Map::new();
    let result = |key: &str| counts.get(key).copied().unwrap_or(0);
    part.insert(
        "results".into(),
        json!({
            "failsByTestFailure": result("failsByTestFailure"),
            "failsByBuildOrLoad": result("failsByBuildOrLoad"),
            "passes": result("passes"),
            "movedNotProof": result("movedNotProof"),
            "notRun": result("notRun"),
            "unknown": result("unknown"),
        }),
    );
    part.insert(
        "repairs".into(),
        json!({
            "strengthened": strengthened,
            "added": added,
            "removed": removed,
        }),
    );
    if !latest.is_empty() {
        use adlc_review::pass_on_base::PassClass;
        part.insert(
            "classes".into(),
            json!({
                "preservesBehaviour": class_count(PassClass::PreservesBehaviour),
                "behaviourAlreadyOnBase": class_count(PassClass::BehaviourAlreadyOnBase),
                "weak": class_count(PassClass::Weak),
                "duplicate": class_count(PassClass::Duplicate),
                "incorrect": class_count(PassClass::Incorrect),
                "other": class_count(PassClass::Other),
            }),
        );
    }
    Some(Value::Object(part))
}

/// The refused pass-on-base tries in the log: whether any happened, and the changed test
/// paths that the refusal listed. A later proving try compared with them separates a
/// strengthened file from an added one.
fn refused_pass_on_base(entries: &[Value]) -> (bool, BTreeSet<String>) {
    let mut had = false;
    let mut paths = BTreeSet::new();
    for entry in entries {
        if entry["request"]["op"] != "done" || entry["reply"]["ok"] != false {
            continue;
        }
        let refusal = &entry["reply"]["refusal"];
        let message = refusal["message"].as_str().unwrap_or_default();
        let pass = entry["cause"] == "base-proof-passes-on-base"
            || refusal["code"] == "base-proof-passes-on-base"
            || message.starts_with("The tests pass on the base, so they prove nothing.");
        if !pass {
            continue;
        }
        had = true;
        let Some((_, rest)) = message.split_once("Changed tests:") else {
            continue;
        };
        for segment in rest.trim_end_matches('.').split("; ") {
            let Some(after) = segment.trim_start().strip_prefix('`') else {
                continue;
            };
            let Some((path, _)) = after.split_once('`') else {
                continue;
            };
            if !path.is_empty() {
                paths.insert(path.to_owned());
            }
        }
    }
    (had, paths)
}

/// The number of branch tests that a repair removed, from the run's `test-removals.json`
/// record when it has one. A run without that record has no removal.
fn removed_repairs(top: Option<&Path>, st: &RunState) -> u64 {
    let Some(top) = top else {
        return 0;
    };
    crate::signals::removal_records(top, st.folder(), Some(&st.run))
        .ok()
        .flatten()
        .map_or(0, |records| records.removals.len() as u64)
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

/// ADLC builds that ran the run, in order, from the `adlc-changed` lines of the log.
/// `current` is the build that takes the section. Each build has `version` and `build`. A
/// build that took over in the run also has `step`, the step that was open, `round`, the
/// feedback round it was in, and `after`, the last refusal or stop of that step before it. A
/// build whose writer has a `commitTime` keeps it.
pub(super) fn adlc_builds(entries: &[Value], current: &Value) -> Vec<Value> {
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
        if entry["event"] == crate::writer::CHANGED_EVENT || entry["event"] == "core-changed" {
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
            if event["ownerRequest"] == true {
                *items.entry("owner-request").or_default() += 1;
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

    /// Each row: a base-proof evidence entry, the log's tries, the reviewer's classes and the
    /// expected counts. The mapper returns the `baseTests` part or null when it is left out.
    #[test]
    fn base_test_counts_show_each_result_repair_and_class() {
        use adlc_review::pass_on_base::{ClassEntry, PassClass};
        let proof = |entries: Value| json!({"schema":"adlc.base-proof/1", "baseResults":entries});
        let refused = |path: &str| {
            json!({
                "request": {"op": "done"},
                "reply": {
                    "ok": false,
                    "refusal": {
                        "code": "not-ready",
                        "message": format!("The tests pass on the base, so they prove nothing. Run A result: exit code 0. Changed tests: `{path}`: passes on base, not proof.")
                    }
                },
                "cause": "base-proof-passes-on-base"
            })
        };
        let results = |fails_by_test: u64, build: u64, passes: u64, not_run: u64, unknown: u64| {
            json!({
                "failsByTestFailure": fails_by_test,
                "failsByBuildOrLoad": build,
                "passes": passes,
                "movedNotProof": 0,
                "notRun": not_run,
                "unknown": unknown,
            })
        };
        let repairs = |strengthened: u64, added: u64, removed: u64| json!({"strengthened": strengthened, "added": added, "removed": removed});
        let classes = |weak: u64| {
            if weak == 0 {
                Value::Null
            } else {
                json!({
                    "preservesBehaviour": 0,
                    "behaviourAlreadyOnBase": 0,
                    "weak": weak,
                    "duplicate": 0,
                    "incorrect": 0,
                    "other": 0,
                })
            }
        };
        struct Row {
            name: &'static str,
            proof: Value,
            log: Vec<Value>,
            classes: Vec<ClassEntry>,
            removed: u64,
            results: Value,
            repairs: Value,
            class_counts: Value,
        }
        let rows = [
            Row {
                name: "fails by a reported test failure",
                proof: proof(
                    json!([{"path":"tests/a.rs","result":"unknown","runBFailure":"test-failure"}]),
                ),
                log: vec![],
                classes: vec![],
                removed: 0,
                results: results(1, 0, 0, 0, 0),
                repairs: repairs(0, 0, 0),
                class_counts: classes(0),
            },
            Row {
                name: "fails by build or load",
                proof: proof(
                    json!([{"path":"tests/a.rs","result":"unknown","runBFailure":"build-failure"}]),
                ),
                log: vec![],
                classes: vec![],
                removed: 0,
                results: results(0, 1, 0, 0, 0),
                repairs: repairs(0, 0, 0),
                class_counts: classes(0),
            },
            Row {
                name: "passes on the base",
                proof: proof(
                    json!([{"path":"tests/a.rs","result":"passes","label":"passes on base, not proof"}]),
                ),
                log: vec![],
                classes: vec![],
                removed: 0,
                results: results(0, 0, 1, 0, 0),
                repairs: repairs(0, 0, 0),
                class_counts: classes(0),
            },
            Row {
                name: "moved test file passes on the base at its old path",
                proof: proof(json!([{
                    "path":"tests/moved.rs",
                    "result":"passes",
                    "label":"moved, passes on base, not proof",
                    "runBFailure":"build-failure",
                    "rename":{"from":"tests/old.rs","matched":2}
                }])),
                log: vec![],
                classes: vec![],
                removed: 0,
                results: json!({
                    "failsByTestFailure": 0,
                    "failsByBuildOrLoad": 0,
                    "passes": 0,
                    "movedNotProof": 1,
                    "notRun": 0,
                    "unknown": 0,
                }),
                repairs: repairs(0, 0, 0),
                class_counts: classes(0),
            },
            Row {
                name: "not run",
                proof: proof(json!([{"path":"tests/a.rs","result":"unknown"}])),
                log: vec![],
                classes: vec![],
                removed: 0,
                results: results(0, 0, 0, 1, 0),
                repairs: repairs(0, 0, 0),
                class_counts: classes(0),
            },
            Row {
                name: "unknown failure kind",
                proof: proof(
                    json!([{"path":"tests/a.rs","result":"unknown","runBFailure":"unexplained"}]),
                ),
                log: vec![],
                classes: vec![],
                removed: 0,
                results: results(0, 0, 0, 0, 1),
                repairs: repairs(0, 0, 0),
                class_counts: classes(0),
            },
            Row {
                name: "base test fails",
                proof: proof(json!([{"path":"tests/a.rs","result":"fails"}])),
                log: vec![],
                classes: vec![],
                removed: 0,
                results: results(1, 0, 0, 0, 0),
                repairs: repairs(0, 0, 0),
                class_counts: classes(0),
            },
            Row {
                name: "refused pass-on-base then strengthened",
                proof: proof(
                    json!([{"path":"tests/a.rs","result":"passes","runBFailure":"test-failure"}]),
                ),
                log: vec![refused("tests/a.rs")],
                classes: vec![],
                removed: 0,
                results: results(1, 0, 0, 0, 0),
                repairs: repairs(1, 0, 0),
                class_counts: classes(0),
            },
            Row {
                name: "refused pass-on-base then added",
                proof: proof(json!([
                    {"path":"tests/a.rs","result":"passes","label":"passes on base, not proof"},
                    {"path":"tests/b.rs","result":"unknown","runBFailure":"test-failure"}
                ])),
                log: vec![refused("tests/a.rs")],
                classes: vec![],
                removed: 0,
                results: results(1, 0, 1, 0, 0),
                repairs: repairs(0, 1, 0),
                class_counts: classes(0),
            },
            Row {
                name: "removed branch test",
                proof: proof(
                    json!([{"path":"tests/pass.rs","result":"passes","label":"passes on base, not proof"}]),
                ),
                log: vec![],
                classes: vec![],
                removed: 1,
                results: results(0, 0, 1, 0, 0),
                repairs: repairs(0, 0, 1),
                class_counts: classes(0),
            },
            Row {
                name: "reviewer class recorded for a pass-on-base file",
                proof: proof(
                    json!([{"path":"tests/a.rs","result":"passes","label":"passes on base, not proof"}]),
                ),
                log: vec![],
                classes: vec![ClassEntry {
                    path: "tests/a.rs".into(),
                    class: PassClass::Weak,
                }],
                removed: 0,
                results: results(0, 0, 1, 0, 0),
                repairs: repairs(0, 0, 0),
                class_counts: classes(1),
            },
            Row {
                name: "no class when the reviewer gives none",
                proof: proof(
                    json!([{"path":"tests/a.rs","result":"passes","label":"passes on base, not proof"}]),
                ),
                log: vec![],
                classes: vec![],
                removed: 0,
                results: results(0, 0, 1, 0, 0),
                repairs: repairs(0, 0, 0),
                class_counts: classes(0),
            },
        ];
        for row in rows {
            let got = base_tests_from(&row.proof, &row.log, &row.classes, row.removed).unwrap();
            assert_eq!(got["results"], row.results, "{}", row.name);
            assert_eq!(got["repairs"], row.repairs, "{}", row.name);
            assert_eq!(
                got.get("classes").cloned().unwrap_or(Value::Null),
                row.class_counts,
                "{}",
                row.name
            );
        }
        // The removal count reads the run's test-removals.json record when it has one.
        let top = crate::testutil::Scratch::temp("base-test-removals");
        let folder = top.join(".adlc/changes/T-1");
        std::fs::create_dir_all(&folder).unwrap();
        let record = json!({
            "schema": "adlc.test-removals/1",
            "removals": [{
                "path": "tests/a.rs",
                "test": "old",
                "blob": "0000000000000000000000000000000000000000",
                "commit": "0000000000000000000000000000000000000000",
                "base": {"result": "passed", "log": "ok"},
                "head": {"result": "absent", "log": "gone"},
                "reason": {"kind": "duplicate", "detail": "Another test checks it."}
            }]
        });
        std::fs::write(folder.join("test-removals.json"), record.to_string()).unwrap();
        let st: RunState = serde_json::from_value(json!({
            "run": "T-1", "request": "Synthetic request", "session": "s-1", "open": 0,
            "status": "open", "flail": {}, "waiting_for": "agent", "questions": [],
            "answers": [],
        }))
        .unwrap();
        assert_eq!(removed_repairs(Some(&top), &st), 1);
    }
}
