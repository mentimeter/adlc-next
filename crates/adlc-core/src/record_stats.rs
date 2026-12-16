//! `adlc-next stats --records`: the run stats that decision records hold across git history
//! (contract §7.1, "Run stats from the records").
//!
//! It reads each committed `.adlc/changes/<run>/decision-record.json` with a `stats` section,
//! sums the numbers by step, model or month, and writes nothing. A run counts once, from the
//! newest record that has a section. It does not read run folders.

use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How the rows group the steps of the records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Step,
    Model,
    Month,
}

impl By {
    /// The group named by the `--by` value.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "step" => Some(Self::Step),
            "model" => Some(Self::Model),
            "month" => Some(Self::Month),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Step => "step",
            Self::Model => "model",
            Self::Month => "month",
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
        self.rounds += step["rounds"]
            .as_array()
            .map_or(0, |rounds| rounds.len() as u64);
        self.wall.add(step["wallMs"].as_u64());
        self.owner.add(step["ownerWaitMs"].as_u64());
        self.core.add(step["coreMs"].as_u64());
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
        let complete = entry["tokensComplete"] == true;
        let input = token("input") + token("cacheRead") + token("cacheWrite");
        let output = token("output") + token("reasoning");
        self.input.add(Some(input).filter(|_| complete));
        self.output.add(Some(output).filter(|_| complete));
        self.cost += entry["costUsd"]["value"].as_f64().unwrap_or(0.0);
        self.cost_complete &= entry["costUsd"]["complete"] == true;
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
            "coreMs": time(&self.core),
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

/// The newest committed record with a `stats` section of each run, in the history of every ref.
fn read_records(top: &Path) -> Result<(Vec<Found>, usize), Refusal> {
    let listing = crate::git::git_read(
        top,
        &[
            // The trusted reader takes pathspecs literally. This one is the core's own glob.
            "--no-literal-pathspecs",
            "log",
            "--all",
            "--no-renames",
            "--no-ext-diff",
            "--diff-filter=AM",
            "--raw",
            "--no-abbrev",
            "--format=%x01%cs",
            "--",
            ":(glob).adlc/changes/*/decision-record.json",
        ],
    )?;
    let mut month = String::new();
    let mut seen = BTreeSet::new();
    let mut with_stats = BTreeSet::new();
    let mut found = Vec::new();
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
        let [".adlc", "changes", folder, "decision-record.json"] = parts.as_slice() else {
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
    Ok((found, seen.len()))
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

/// The `stats --records` reply for the clone at `cwd`.
pub fn records(cwd: &Path, by: By) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let (found, records) = read_records(&repo.top)?;
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for record in &found {
        for step in record.stats["steps"].as_array().into_iter().flatten() {
            let name = step["step"].as_str().unwrap_or("unknown");
            let usage = step["usage"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            match by {
                By::Step | By::Month => {
                    let key = if by == By::Step { name } else { &record.month };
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
                        let alias = entry["model"]["alias"].as_str().unwrap_or("unknown");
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
    keys.sort_by_key(|key| rank(key, by));
    Ok(json!({
        "ok": true,
        "by": by.name(),
        "records": records,
        "runs": found.len(),
        "rows": keys.iter().map(|key| rows[*key].to_json(key)).collect::<Vec<_>>(),
    }))
}

/// The text form of a `stats --records` reply.
pub fn render(reply: &Value) -> String {
    let rows = reply["rows"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return "no record has stats\n".to_owned();
    }
    let by = reply["by"].as_str().unwrap_or("step");
    let mut table = vec![[
        by.to_owned(),
        "runs".into(),
        "rounds".into(),
        "wall".into(),
        "owner_wait".into(),
        "core".into(),
        "refused".into(),
        "tokens_in".into(),
        "tokens_out".into(),
        "cost_usd".into(),
    ]];
    let mut partial = false;
    for row in &rows {
        let timed = !row["wallMs"].is_null();
        let time_mark = if row["timeComplete"] == false {
            "+"
        } else {
            ""
        };
        let token_mark = if row["tokensComplete"] == true {
            ""
        } else {
            "+"
        };
        let cost_mark = if row["costComplete"] == true { "" } else { "+" };
        partial |= !time_mark.is_empty() || !token_mark.is_empty() || !cost_mark.is_empty();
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
            time("coreMs"),
            number("refusals"),
            format!(
                "{}{token_mark}",
                crate::run_stats::count(row["inputTokens"].as_u64().unwrap_or(0))
            ),
            format!(
                "{}{token_mark}",
                crate::run_stats::count(row["outputTokens"].as_u64().unwrap_or(0))
            ),
            format!("{:.2}{cost_mark}", row["costUsd"].as_f64().unwrap_or(0.0)),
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
    if partial {
        out.push_str("+ Some values are unknown. The number is a lower bound.\n");
    }
    out.push_str(&format!(
        "{} runs with stats, of {} runs with a record.\n",
        reply["runs"], reply["records"]
    ));
    out
}
