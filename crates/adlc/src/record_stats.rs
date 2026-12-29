//! `adlc-next stats --records`: the run stats that run records hold across git history
//! (contract §7.1, "Run stats from the records").
//!
//! It reads each committed `.adlc/changes/<run>/run-record.json` with a `stats` section,
//! sums the numbers by step, model, month or core version, and writes nothing. A run counts once, from the
//! newest record that has a section. It also counts how often review raised a `light` run,
//! from the `reviewLevel` of each run's newest record. It does not read run folders.

use crate::refusal::Refusal;
use crate::run_stats::read;
use crate::stats::{ReviewRaises, render_review_raises};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How the rows group the steps of the records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Step,
    Model,
    Month,
    Version,
}

impl By {
    /// The group named by the `--by` value.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "step" => Some(Self::Step),
            "model" => Some(Self::Model),
            "month" => Some(Self::Month),
            "version" => Some(Self::Version),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Step => "step",
            Self::Model => "model",
            Self::Month => "month",
            Self::Version => "version",
        }
    }
}

/// The most records that one call reads.
const MAX_RECORDS: usize = 20_000;
/// The most bytes of one record that the call parses.
const MAX_RECORD_BYTES: usize = 4 << 20;

/// A sum of numbers, with whether each of them was known.
struct Sum {
    value: u64,
    complete: bool,
}

impl Sum {
    fn new() -> Self {
        Self {
            value: 0,
            complete: true,
        }
    }

    fn add(&mut self, value: Option<u64>) {
        match value {
            Some(value) => self.value = self.value.saturating_add(value),
            None => self.complete = false,
        }
    }
}

struct Row {
    runs: BTreeSet<String>,
    rounds: u64,
    wall: Sum,
    owner: Sum,
    core: Sum,
    build_ms: u64,
    test_ms: u64,
    refusals: u64,
    input: Sum,
    output: Sum,
    cost: f64,
    cost_complete: bool,
    /// Whether the key holds step times. A model row holds none.
    timed: bool,
}

impl Row {
    fn new(timed: bool) -> Self {
        Self {
            runs: BTreeSet::new(),
            rounds: 0,
            wall: Sum::new(),
            owner: Sum::new(),
            core: Sum::new(),
            build_ms: 0,
            test_ms: 0,
            refusals: 0,
            input: Sum::new(),
            output: Sum::new(),
            cost: 0.0,
            cost_complete: true,
            timed,
        }
    }

    fn add_times(&mut self, run: &str, step: &Value) {
        self.runs.insert(run.to_owned());
        self.rounds += read::rounds(step);
        self.wall.add(step["wallMs"].as_u64());
        self.owner.add(read::owner_wait(step));
        self.core.add(crate::run_stats::read::adlc_ms(step));
        self.build_ms = self
            .build_ms
            .saturating_add(step["buildMs"].as_u64().unwrap_or(0));
        self.test_ms = self
            .test_ms
            .saturating_add(step["testMs"].as_u64().unwrap_or(0));
        self.refusals += step["refusals"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(_, count)| count.as_u64())
            .sum::<u64>();
    }

    fn add_usage(&mut self, run: &str, entry: &Value) {
        self.runs.insert(run.to_owned());
        let token = |kind: &str| entry["tokens"][kind].as_u64().unwrap_or(0);
        let complete = read::tokens_complete(entry);
        let input = token("input") + token("cacheRead") + token("cacheWrite");
        let output = token("output") + token("reasoning");
        self.input.add(Some(input).filter(|_| complete));
        self.output.add(Some(output).filter(|_| complete));
        let (cost, complete) = read::cost(entry);
        self.cost += cost;
        self.cost_complete &= complete;
    }

    fn to_json(&self, key: &str) -> Value {
        let time = |sum: &Sum| {
            if self.timed {
                json!(sum.value)
            } else {
                Value::Null
            }
        };
        json!({
            "key": key,
            "runs": self.runs.len(),
            "rounds": self.timed.then_some(self.rounds),
            "wallMs": time(&self.wall),
            "ownerWaitMs": time(&self.owner),
            "adlcMs": time(&self.core),
            "buildMs": self.timed.then_some(self.build_ms),
            "testMs": self.timed.then_some(self.test_ms),
            "timeComplete": self.timed.then_some(self.wall.complete && self.owner.complete && self.core.complete),
            "refusals": self.timed.then_some(self.refusals),
            "inputTokens": self.input.value,
            "outputTokens": self.output.value,
            "tokensComplete": self.input.complete && self.output.complete,
            "costUsd": self.cost,
            "costComplete": self.cost_complete,
        })
    }
}

/// One committed record with a `stats` section: the run, the month of its commit and the section.
struct Found {
    run: String,
    month: String,
    stats: Value,
}

/// What the committed records hold: the newest record with a `stats` section of each run, the
/// number of runs with a record, and the `reviewLevel` part of the newest record of each run.
struct Read {
    found: Vec<Found>,
    runs: usize,
    newest: BTreeMap<String, Value>,
}

/// The newest committed record with a `stats` section of each run, in the history of every ref.
fn read_records(top: &Path) -> Result<Read, Refusal> {
    let _ = adlc_evidence::fetch_record_refs(top);
    let listing = crate::git::git_read(
        top,
        &[
            // The trusted reader takes pathspecs literally. This one is ADLC's own glob.
            "--no-literal-pathspecs",
            "log",
            "--all",
            "--root",
            "--no-renames",
            "--no-ext-diff",
            "--diff-filter=AM",
            "--raw",
            "--no-abbrev",
            "--format=%x01%cs",
            "--",
            ":(glob).adlc/changes/*/run-record.json",
        ],
    )?;
    let mut month = String::new();
    let mut seen = BTreeSet::new();
    let mut with_stats = BTreeSet::new();
    let mut found = Vec::new();
    let mut newest = BTreeMap::new();
    let mut read = 0;
    for line in listing.lines() {
        if let Some(date) = line.strip_prefix('\u{1}') {
            month = date.chars().take(7).collect();
            continue;
        }
        let Some((fields, path)) = line.strip_prefix(':').and_then(|l| l.split_once('\t')) else {
            continue;
        };
        let blob = fields.split(' ').nth(3).unwrap_or_default();
        let parts: Vec<&str> = path.split('/').collect();
        let [".adlc", "changes", folder, "run-record.json"] = parts.as_slice() else {
            continue;
        };
        if !adlc_evidence::object_id(blob) {
            seen.insert((*folder).to_owned());
            continue;
        }
        read += 1;
        if read > MAX_RECORDS {
            break;
        }
        let Ok(text) = crate::git::git_read(top, &["cat-file", "blob", blob]) else {
            seen.insert((*folder).to_owned());
            continue;
        };
        if text.len() > MAX_RECORD_BYTES {
            seen.insert((*folder).to_owned());
            continue;
        }
        let Ok(mut record) = serde_json::from_str::<Value>(&text) else {
            seen.insert((*folder).to_owned());
            continue;
        };
        let run = record["run"].as_str().unwrap_or(folder).to_owned();
        if !seen.contains(&run) {
            let review_level = record["reviewLevel"].take();
            let level = record["level"].take();
            newest.insert(
                run.clone(),
                json!({"reviewLevel": review_level, "level": level}),
            );
        }
        seen.insert(run.clone());
        if with_stats.contains(&run) {
            continue;
        }
        let stats = record["stats"].take();
        if stats["steps"].is_array() {
            with_stats.insert(run.clone());
            found.push(Found {
                run,
                month: month.clone(),
                stats,
            });
        }
    }
    Ok(Read {
        found,
        runs: seen.len(),
        newest,
    })
}

/// How often review raised a `light` run, from the `reviewLevel` of the newest record of each
/// run. A record without `reviewLevel`, or with one from another level or without a boolean
/// `raised`, counts as no run (§7.1, "Review raises").
pub fn review_raises<'a>(records: impl IntoIterator<Item = &'a Value>) -> ReviewRaises {
    let mut out = ReviewRaises {
        light_runs: 0,
        raised: 0,
    };
    for record in records {
        let level = &record["reviewLevel"];
        if level["from"] != "light" {
            continue;
        }
        let Some(raised) = level["raised"].as_bool() else {
            continue;
        };
        out.light_runs += 1;
        out.raised += u64::from(raised);
    }
    out
}

/// The cause of one raise as `stats --records` groups it: the signal with its tag, or with its
/// origin, else the origin alone.
fn cause_key(change: &Value) -> Option<String> {
    let origin = change["origin"].as_str()?;
    Some(match (change["signal"].as_str(), change["tag"].as_str()) {
        (Some(signal), Some(tag)) => format!("{signal} ({tag})"),
        (Some(signal), None) => format!("{signal} ({origin})"),
        (None, _) => origin.to_owned(),
    })
}

fn canonical_size(value: &Value) -> Option<&'static str> {
    adlc_ticket::canonical_size(value.as_str()?)
}

/// The entries and runs of one raise, with the counts of each cause.
struct RaiseGroup {
    changes: u64,
    runs: u64,
    causes: BTreeMap<String, u64>,
}

/// The level shares, the most common cause of each raise and the light misses over the newest
/// record of each run (contract §7.1, "Levels from the records").
pub fn levels<'a>(records: impl IntoIterator<Item = &'a Value>) -> Value {
    let mut runs = 0u64;
    let mut final_counts: BTreeMap<&'static str, u64> = BTreeMap::new();
    for level in ["quick", "light", "full", "deep"] {
        final_counts.insert(level, 0);
    }
    let mut raises: BTreeMap<(&'static str, &'static str), RaiseGroup> = BTreeMap::new();
    let mut light_starts = 0u64;
    let mut missed_lines = 0u64;
    let mut missed_modules = 0u64;
    let mut missed_both = 0u64;
    for record in records {
        let level = &record["level"];
        let Some(final_level) = canonical_size(&level["final"]) else {
            continue;
        };
        runs += 1;
        *final_counts.entry(final_level).or_default() += 1;
        let changes = level["changes"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut seen_groups: BTreeSet<(&'static str, &'static str)> = BTreeSet::new();
        for change in changes {
            let (Some(from), Some(to)) = (
                canonical_size(&change["from"]),
                canonical_size(&change["to"]),
            ) else {
                continue;
            };
            let (Some(from_rank), Some(to_rank)) = (
                adlc_signals::steps::size_rank(from),
                adlc_signals::steps::size_rank(to),
            ) else {
                continue;
            };
            if to_rank <= from_rank {
                continue;
            }
            let entry = raises.entry((from, to)).or_insert_with(|| RaiseGroup {
                changes: 0,
                runs: 0,
                causes: BTreeMap::new(),
            });
            entry.changes += 1;
            if seen_groups.insert((from, to)) {
                entry.runs += 1;
            }
            if let Some(cause) = cause_key(change) {
                *entry.causes.entry(cause).or_default() += 1;
            }
        }
        if canonical_size(&level["start"]) == Some("light") {
            light_starts += 1;
            let first_light = changes
                .iter()
                .find(|change| canonical_size(&change["from"]) == Some("light"));
            let limit_cause = first_light.is_some_and(|change| {
                matches!(
                    change["origin"].as_str(),
                    Some(
                        "light line limit"
                            | "light module limit"
                            | "light line and module limits"
                            | "plan scope"
                    )
                )
            });
            if final_level == "full"
                && limit_cause
                && let (Some(lines), Some(modules), Some(limit)) = (
                    level["diff"]["lines"].as_u64(),
                    level["diff"]["modules"].as_u64(),
                    level["diff"]["lightLines"].as_u64(),
                )
            {
                let over_lines = lines > limit;
                let over_modules = modules > 1;
                match (over_lines, over_modules) {
                    (true, true) => missed_both += 1,
                    (true, false) => missed_lines += 1,
                    (false, true) => missed_modules += 1,
                    (false, false) => {}
                }
            }
        }
    }
    let order = |level: &str| adlc_signals::steps::size_rank(level).unwrap_or(usize::MAX);
    let mut raise_keys: Vec<(&'static str, &'static str)> = raises.keys().copied().collect();
    raise_keys.sort_by_key(|(from, to)| (order(from), order(to)));
    let raises: Vec<Value> = raise_keys
        .into_iter()
        .map(|key| {
            let group = &raises[&key];
            let most = group
                .causes
                .iter()
                .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
                .map(|(cause, count)| json!({"cause": cause, "causeChanges": count}));
            let mut row = json!({
                "from": key.0,
                "to": key.1,
                "changes": group.changes,
                "runs": group.runs,
            });
            if let Some(most) = most {
                row["cause"] = most["cause"].clone();
                row["causeChanges"] = most["causeChanges"].clone();
            }
            row
        })
        .collect();
    json!({
        "runs": runs,
        "final": final_counts,
        "raises": raises,
        "lightMisses": {
            "lightStarts": light_starts,
            "lines": missed_lines,
            "modules": missed_modules,
            "both": missed_both,
        },
    })
}

/// The percent of `count` of `runs`, rounded down.
fn share(count: u64, runs: u64) -> u64 {
    count.saturating_mul(100) / runs
}

/// The level lines of `stats --records`. Empty without a run that holds a level.
pub fn render_levels(levels: &Value, out: &mut String) {
    let runs = levels["runs"].as_u64().unwrap_or(0);
    if runs == 0 {
        return;
    }
    let count = |level: &str| levels["final"][level].as_u64().unwrap_or(0);
    out.push_str(&format!(
        "levels: {runs} runs, quick {} ({}%), light {} ({}%), full {} ({}%), deep {} ({}%)\n",
        count("quick"),
        share(count("quick"), runs),
        count("light"),
        share(count("light"), runs),
        count("full"),
        share(count("full"), runs),
        count("deep"),
        share(count("deep"), runs),
    ));
    for raise in levels["raises"].as_array().into_iter().flatten() {
        let Some(cause) = raise["cause"].as_str() else {
            continue;
        };
        out.push_str(&format!(
            "raise {} to {}: {} in {} runs, most often {} ({})\n",
            raise["from"].as_str().unwrap_or_default(),
            raise["to"].as_str().unwrap_or_default(),
            raise["changes"].as_u64().unwrap_or(0),
            raise["runs"].as_u64().unwrap_or(0),
            cause,
            raise["causeChanges"].as_u64().unwrap_or(0),
        ));
    }
    let missed = &levels["lightMisses"];
    let count = |key: &str| missed[key].as_u64().unwrap_or(0);
    out.push_str(&format!(
        "missed light only by the line limit: {} of {runs} runs ({}%); only by the module limit: {} of {runs} runs ({}%); by both: {} of {runs} runs ({}%)\n",
        count("lines"),
        share(count("lines"), runs),
        count("modules"),
        share(count("modules"), runs),
        count("both"),
        share(count("both"), runs),
    ));
}

/// The sort position of a step id: the built-in order first, then the rest by id.
fn rank(key: &str, by: By) -> (usize, String) {
    let order = crate::steps::builtin().ids();
    match by {
        By::Step => (
            order
                .iter()
                .position(|id| *id == key)
                .unwrap_or(order.len()),
            key.to_owned(),
        ),
        _ => (0, key.to_owned()),
    }
}

/// The review counts that the totals keep for each reviewer, in the order of the text table.
const FINDING_COUNTS: [&str; 6] = [
    "raised",
    "confirmed",
    "dismissed",
    "notFixed",
    "disputed",
    "followUps",
];

/// The base-test totals of the counted sections: their count and the sums by group and key.
type BaseTestTotals = (u64, BTreeMap<&'static str, BTreeMap<&'static str, u64>>);

/// The base-test count keys of each part, in the order of the totals and text.
const BASE_TEST_GROUPS: [(&str, &[&str]); 3] = [
    (
        "results",
        &[
            "failsByTestFailure",
            "failsByBuildOrLoad",
            "passes",
            "movedNotProof",
            "notRun",
            "unknown",
        ],
    ),
    ("repairs", &["strengthened", "added", "removed"]),
    (
        "classes",
        &[
            "preservesBehaviour",
            "behaviourAlreadyOnBase",
            "weak",
            "duplicate",
            "incorrect",
            "other",
        ],
    ),
];

/// The totals of the parts beside `steps` over the `stats` sections of the runs: the
/// retroactive runs, the planned scope, the feedback rounds and the review findings by
/// reviewer (contract §7.1, "Run stats from the records"). A part that no section holds has
/// zero runs.
pub fn totals<'a>(sections: impl IntoIterator<Item = &'a Value>) -> Value {
    let mut retroactive = (0u64, Sum::new());
    let mut scope = [0u64; 4];
    let mut rounds = RoundTotals::default();
    let mut findings = BTreeMap::<(String, String), (BTreeSet<usize>, [u64; 6])>::new();
    let mut changes = CoreChanges::default();
    let mut classic: Option<(u64, u64, BTreeMap<String, u64>)> = None;
    let mut base_tests: Option<BaseTestTotals> = None;
    for (index, stats) in sections.into_iter().enumerate() {
        changes.add(crate::run_stats::read::adlc_builds(stats).unwrap_or(&Value::Null));
        if let Some(part) = stats
            .get("classic")
            .filter(|part| part["mutants"].is_u64() && part["classic"].is_u64())
        {
            let totals = classic.get_or_insert_with(|| (0, 0, BTreeMap::new()));
            totals.0 = totals
                .0
                .saturating_add(part["mutants"].as_u64().unwrap_or(0));
            totals.1 = totals
                .1
                .saturating_add(part["classic"].as_u64().unwrap_or(0));
            for (reason, count) in part["reasons"].as_object().into_iter().flatten() {
                let sum = totals.2.entry(reason.clone()).or_default();
                *sum = sum.saturating_add(count.as_u64().unwrap_or(0));
            }
        }
        if let Some(part) = stats.get("retroactive").filter(|part| part.is_object()) {
            retroactive.0 += 1;
            retroactive.1.add(part["commits"].as_u64());
        }
        if let Some(part) = stats.get("baseTests").filter(|part| part.is_object()) {
            let totals = base_tests.get_or_insert_with(|| {
                let groups = BASE_TEST_GROUPS
                    .iter()
                    .map(|(group, keys)| {
                        (
                            *group,
                            keys.iter()
                                .map(|key| (*key, 0u64))
                                .collect::<BTreeMap<_, _>>(),
                        )
                    })
                    .collect();
                (0, groups)
            });
            totals.0 += 1;
            for (group, keys) in BASE_TEST_GROUPS {
                for key in keys {
                    *totals
                        .1
                        .get_mut(group)
                        .and_then(|map| map.get_mut(key))
                        .expect("base-test count key") += part[group][*key].as_u64().unwrap_or(0);
                }
            }
        }
        if let Some(part) = stats.get("scope").filter(|part| part.is_object()) {
            let unplanned = part["unplanned"].as_u64().unwrap_or(0);
            scope[0] += 1;
            scope[1] += u64::from(unplanned > 0);
            scope[2] += part["changed"].as_u64().unwrap_or(0);
            scope[3] += unplanned;
        }
        rounds.add(&stats["feedbackRounds"]);
        for step in stats["findings"].as_array().into_iter().flatten() {
            let name = step["step"].as_str().unwrap_or("unknown");
            for reviewer in step["reviewers"].as_array().into_iter().flatten() {
                let id = reviewer["id"].as_str().unwrap_or("unknown");
                let (runs, counts) = findings
                    .entry((name.to_owned(), id.to_owned()))
                    .or_default();
                runs.insert(index);
                for (count, key) in counts.iter_mut().zip(FINDING_COUNTS) {
                    *count += reviewer[key].as_u64().unwrap_or(0);
                }
            }
        }
    }
    let mut keys: Vec<&(String, String)> = findings.keys().collect();
    keys.sort_by_key(|(step, id)| (rank(step, By::Step), id.clone()));
    let findings: Vec<Value> = keys
        .into_iter()
        .map(|key| {
            let (runs, counts) = &findings[key];
            let mut row = serde_json::Map::new();
            row.insert("step".into(), json!(key.0));
            row.insert("id".into(), json!(key.1));
            row.insert("runs".into(), json!(runs.len()));
            for (count, name) in counts.iter().zip(FINDING_COUNTS) {
                row.insert(name.into(), json!(count));
            }
            Value::Object(row)
        })
        .collect();
    let mut totals = json!({
        "retroactive": {
            "runs": retroactive.0,
            "commits": retroactive.1.value,
            "countComplete": retroactive.1.complete,
        },
        "scope": {
            "runs": scope[0],
            "unplannedRuns": scope[1],
            "changed": scope[2],
            "unplanned": scope[3],
        },
        "feedbackRounds": rounds.to_json(),
        "findings": findings,
        "adlcChanges": changes.to_json(),
    });
    if let Some((mutants, classic, reasons)) = classic {
        totals["classicPath"] = json!({
            "mutants": mutants,
            "classic": classic,
            "reasons": reasons,
        });
    }
    if let Some((runs, groups)) = base_tests {
        let mut part = serde_json::Map::new();
        part.insert("runs".into(), json!(runs));
        for (group, counts) in groups {
            part.insert(group.into(), json!(counts));
        }
        totals["baseTests"] = Value::Object(part);
    }
    totals
}

/// ADLC builds that took over a run after it started.
#[derive(Default)]
struct CoreChanges {
    runs: u64,
    changes: u64,
    steps: BTreeMap<String, u64>,
    after_refusal: BTreeMap<String, u64>,
    after_stop: u64,
}

impl CoreChanges {
    fn add(&mut self, cores: &Value) {
        let later = cores
            .as_array()
            .map_or(&[][..], |cores| cores.get(1..).unwrap_or_default());
        if later.is_empty() {
            return;
        }
        self.runs += 1;
        for core in later {
            self.changes += 1;
            let step = core["step"].as_str().unwrap_or("unknown");
            *self.steps.entry(step.to_owned()).or_default() += 1;
            if core["after"]["stopped"] == true {
                self.after_stop += 1;
            } else if let Some(code) = core["after"]["refusal"].as_str() {
                *self.after_refusal.entry(code.to_owned()).or_default() += 1;
            }
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "runs": self.runs,
            "changes": self.changes,
            "steps": self.steps,
            "afterRefusal": self.after_refusal,
            "afterStop": self.after_stop,
        })
    }
}

/// The sums of the feedback rounds of the runs.
#[derive(Default)]
struct RoundTotals {
    runs: u64,
    rounds: u64,
    items: BTreeMap<String, u64>,
    adopted: u64,
    wall: Option<Sum>,
    cost: f64,
    cost_unknown: bool,
}

impl RoundTotals {
    fn add(&mut self, rounds: &Value) {
        let rounds = rounds.as_array().map(Vec::as_slice).unwrap_or_default();
        if rounds.is_empty() {
            return;
        }
        self.runs += 1;
        let wall = self.wall.get_or_insert_with(Sum::new);
        for round in rounds {
            self.rounds += 1;
            for (kind, count) in round["items"].as_object().into_iter().flatten() {
                *self.items.entry(kind.clone()).or_default() += count.as_u64().unwrap_or(0);
            }
            self.adopted += round["adopted"].as_u64().unwrap_or(0);
            for step in round["steps"].as_array().into_iter().flatten() {
                wall.add(step["wallMs"].as_u64());
            }
            // A round that ADLC took without its usage has no `costUsd`.
            if round.get("costUsd").is_none() {
                self.cost_unknown = true;
                continue;
            }
            let (cost, complete) = read::cost(round);
            self.cost += cost;
            self.cost_unknown |= !complete;
        }
    }

    fn to_json(&self) -> Value {
        let wall = self.wall.as_ref();
        json!({
            "runs": self.runs,
            "rounds": self.rounds,
            "items": self.items,
            "adopted": self.adopted,
            "wallMs": wall.map_or(0, |sum| sum.value),
            "timeComplete": wall.is_none_or(|sum| sum.complete),
            "costUsd": (self.cost * 1e9).round() / 1e9,
            "costComplete": !self.cost_unknown,
        })
    }
}

/// The version of the adlc-next build that took a section: the last of its `adlcBuilds`, or `unknown`.
fn finishing_version(stats: &Value) -> &str {
    crate::run_stats::read::adlc_builds(stats)
        .and_then(Value::as_array)
        .and_then(|cores| cores.last())
        .and_then(|core| core["version"].as_str())
        .unwrap_or("unknown")
}

/// Versions in semantic order, oldest first. Text that is not a version, such as `unknown`,
/// follows, by text.
fn version_order(a: &str, b: &str) -> std::cmp::Ordering {
    match crate::writer::compare_versions(a, b) {
        Some(order) => order,
        None => {
            let valid = |v: &str| crate::writer::compare_versions(v, v).is_some();
            valid(b).cmp(&valid(a)).then_with(|| a.cmp(b))
        }
    }
}

/// The `stats --records` reply for the clone at `cwd`.
pub fn records(cwd: &Path, by: By) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let Read {
        found,
        runs: records,
        newest,
    } = read_records(&repo.top)?;
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for record in &found {
        for step in record.stats["steps"].as_array().into_iter().flatten() {
            let name = step["step"].as_str().unwrap_or("unknown");
            let usage = step["usage"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            match by {
                By::Step | By::Month | By::Version => {
                    let key = match by {
                        By::Step => name,
                        By::Month => &record.month,
                        _ => finishing_version(&record.stats),
                    };
                    let row = rows.entry(key.to_owned()).or_insert_with(|| Row::new(true));
                    row.add_times(&record.run, step);
                    for entry in usage {
                        row.add_usage(&record.run, entry);
                    }
                    if !step["usage"].is_array() {
                        row.input.complete = false;
                        row.output.complete = false;
                        row.cost_complete = false;
                    }
                }
                By::Model => {
                    for entry in usage {
                        let alias = read::alias(entry).unwrap_or("unknown");
                        let row = rows
                            .entry(alias.to_owned())
                            .or_insert_with(|| Row::new(false));
                        row.add_usage(&record.run, entry);
                    }
                }
            }
        }
    }
    let mut keys: Vec<&String> = rows.keys().collect();
    if by == By::Version {
        keys.sort_by(|a, b| version_order(a, b));
    } else {
        keys.sort_by_key(|key| rank(key, by));
    }
    Ok(json!({
        "ok": true,
        "by": by.name(),
        "records": records,
        "runs": found.len(),
        "rows": keys.iter().map(|key| rows[*key].to_json(key)).collect::<Vec<_>>(),
        "totals": totals(found.iter().map(|record| &record.stats)),
        "reviewRaises": review_raises(newest.values()).to_json(),
        "levels": levels(newest.values()),
    }))
}

/// The text form of a `stats --records` reply.
pub fn render(reply: &Value) -> String {
    let rows = reply["rows"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        let mut out = "no record has stats\n".to_owned();
        render_review_raises(&reply["reviewRaises"], &mut out);
        render_levels(&reply["levels"], &mut out);
        return out;
    }
    let by = reply["by"].as_str().unwrap_or("step");
    let mut table = vec![[
        by.to_owned(),
        "runs".into(),
        "rounds".into(),
        "wall".into(),
        "owner_wait".into(),
        "adlc".into(),
        "refused".into(),
        "tokens_in".into(),
        "tokens_out".into(),
        "cost_usd".into(),
    ]];
    let mut partial = false;
    for row in &rows {
        let timed = !row["wallMs"].is_null();
        let time_mark = if row["timeComplete"] == false {
            crate::lower_bound::MARK
        } else {
            ""
        };
        let token_mark = if row["tokensComplete"] == true {
            ""
        } else {
            crate::lower_bound::MARK
        };
        let cost_complete = row["costComplete"] == true;
        partial |= !time_mark.is_empty() || !token_mark.is_empty() || !cost_complete;
        let time = |field: &str| {
            if timed {
                format!(
                    "{}{time_mark}",
                    crate::run_stats::duration(row[field].as_u64().unwrap_or(0))
                )
            } else {
                "-".to_owned()
            }
        };
        let number = |field: &str| {
            row[field]
                .as_u64()
                .map_or_else(|| "-".to_owned(), |n| n.to_string())
        };
        table.push([
            row["key"].as_str().unwrap_or_default().to_owned(),
            number("runs"),
            number("rounds"),
            time("wallMs"),
            time("ownerWaitMs"),
            time("adlcMs"),
            number("refusals"),
            format!(
                "{}{token_mark}",
                crate::run_stats::count(row["inputTokens"].as_u64().unwrap_or(0))
            ),
            format!(
                "{}{token_mark}",
                crate::run_stats::count(row["outputTokens"].as_u64().unwrap_or(0))
            ),
            crate::lower_bound::mark(
                format!("{:.2}", row["costUsd"].as_f64().unwrap_or(0.0)),
                cost_complete,
            ),
        ]);
    }
    let widths: Vec<usize> = (0..10)
        .map(|col| {
            table
                .iter()
                .map(|row| row[col].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in &table {
        let mut line = format!("{:<w$}", row[0], w = widths[0]);
        for col in 1..10 {
            line.push_str(&format!("  {:>w$}", row[col], w = widths[col]));
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    let (text, totals_partial) = render_totals(&reply["totals"]);
    out.push_str(&text);
    if partial || totals_partial {
        out.push_str("+ Some values are unknown. The number is a lower bound.\n");
    }
    render_review_raises(&reply["reviewRaises"], &mut out);
    render_levels(&reply["levels"], &mut out);
    out.push_str(&format!(
        "{} runs with stats, of {} runs with a record.\n",
        reply["runs"], reply["records"]
    ));
    out
}

/// A count of a totals part, or 0 when it is left out.
fn n(part: &Value, key: &str) -> u64 {
    part[key].as_u64().unwrap_or(0)
}

/// The lines of the totals under the table: one line for each part that a run holds, and a
/// table of the reviewers. Also whether a total has an unknown part.
pub fn render_totals(totals: &Value) -> (String, bool) {
    let mut out = String::new();
    let mut partial = false;
    let part = &totals["retroactive"];
    if n(part, "runs") > 0 {
        let mark = if part["countComplete"] == false {
            partial = true;
            "+"
        } else {
            ""
        };
        out.push_str(&format!(
            "\nretroactive runs: {}, with {}{mark} commits\n",
            n(part, "runs"),
            n(part, "commits")
        ));
    }
    let part = &totals["baseTests"];
    if n(part, "runs") > 0 {
        let group = |name: &str, keys: &[&str]| -> String {
            keys.iter()
                .map(|key| format!("{key} {}", n(&part[name], key)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut lines = Vec::new();
        for (name, keys) in BASE_TEST_GROUPS {
            lines.push(format!("{name}: {}", group(name, keys)));
        }
        out.push_str(&format!(
            "\nbase tests: {} runs; {}\n",
            n(part, "runs"),
            lines.join("; ")
        ));
    }
    let part = &totals["scope"];
    if n(part, "runs") > 0 {
        out.push_str(&format!(
            "\nchanged files: {} in {} runs, {} outside the planned scope in {} runs\n",
            n(part, "changed"),
            n(part, "runs"),
            n(part, "unplanned"),
            n(part, "unplannedRuns")
        ));
    }
    let part = &totals["feedbackRounds"];
    if n(part, "runs") > 0 {
        let items: Vec<String> = part["items"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(kind, count)| format!("{} {kind}", count.as_u64().unwrap_or(0)))
            .collect();
        let time_mark = if part["timeComplete"] == false {
            "+"
        } else {
            ""
        };
        let cost_mark = if part["costComplete"] == false {
            "+"
        } else {
            ""
        };
        partial |= !time_mark.is_empty() || !cost_mark.is_empty();
        out.push_str(&format!(
            "\nfeedback rounds: {} in {} runs, items: {}, adopted commits: {}, wall {}{time_mark}, cost_usd {:.2}{cost_mark}\n",
            n(part, "rounds"),
            n(part, "runs"),
            if items.is_empty() { "none".to_owned() } else { items.join(", ") },
            n(part, "adopted"),
            crate::run_stats::duration(n(part, "wallMs")),
            part["costUsd"].as_f64().unwrap_or(0.0),
        ));
    }
    if totals["classicPath"].is_object() {
        out.push_str(&format!(
            "\n{}\n",
            crate::stats::classic_path_text(&totals["classicPath"])
        ));
    }
    let part = &totals["adlcChanges"];
    if n(part, "runs") > 0 {
        let counts = |key: &str| -> String {
            let list: Vec<String> = part[key]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, count)| format!("{name} {}", count.as_u64().unwrap_or(0)))
                .collect();
            if list.is_empty() {
                "none".to_owned()
            } else {
                list.join(", ")
            }
        };
        out.push_str(&format!(
            "\nadlc-next changed mid-run: {} times in {} runs, at steps: {}, after refusals: {}, after stops: {}\n",
            n(part, "changes"),
            n(part, "runs"),
            counts("steps"),
            counts("afterRefusal"),
            n(part, "afterStop"),
        ));
    }
    let reviewers = totals["findings"].as_array().cloned().unwrap_or_default();
    if !reviewers.is_empty() {
        let mut table = vec![
            [
                "review_step",
                "reviewer",
                "runs",
                "raised",
                "confirmed",
                "dismissed",
                "not_fixed",
                "disputed",
                "follow_ups",
            ]
            .map(str::to_owned),
        ];
        for row in &reviewers {
            let text = |key: &str| row[key].as_str().unwrap_or_default().to_owned();
            let count = |key: &str| n(row, key).to_string();
            table.push([
                text("step"),
                text("id"),
                count("runs"),
                count("raised"),
                count("confirmed"),
                count("dismissed"),
                count("notFixed"),
                count("disputed"),
                count("followUps"),
            ]);
        }
        out.push('\n');
        out.push_str(&align(&table, 2));
    }
    (out, partial)
}

/// The rows as columns: the first `left` columns to the left, the rest to the right.
fn align<const N: usize>(table: &[[String; N]], left: usize) -> String {
    let widths: Vec<usize> = (0..N)
        .map(|col| {
            table
                .iter()
                .map(|row| row[col].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in table {
        let mut line = String::new();
        for (col, cell) in row.iter().enumerate() {
            if col > 0 {
                line.push_str("  ");
            }
            if col < left {
                line.push_str(&format!("{cell:<w$}", w = widths[col]));
            } else {
                line.push_str(&format!("{cell:>w$}", w = widths[col]));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}
