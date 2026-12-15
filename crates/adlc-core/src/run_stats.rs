//! The run's measurements up to its finish: the `stats` section of the decision record, and the
//! folded block in the pull request description that shows it (contract §7.2, "Run stats").
//!
//! The numbers come from the code that `status` uses: [`timing`] reads `log.jsonl`, and
//! [`run_usage`](crate::run_usage) reads `usage.jsonl` and `spend.jsonl`. This module only
//! arranges them. It holds no session id and no person's name.

use crate::pull_request_step::follow_ups::{one_line, plain};
use crate::state::RunState;
use crate::timing::{self, StepStats};
use adlc_models::spend::{CallKey, Totals};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// What the section covers: the steps up to the finish of the run.
pub(crate) const COVERED_UNTIL: &str = "finish";
/// The title of the folded block in the description.
pub(crate) const BLOCK_TITLE: &str = "ADLC run stats";
/// The most paths that one repeat approval lists.
const MAX_PATHS: usize = 20;
/// The last phase that the section covers. The `pull-request` step is phase 7.
const LAST_PHASE: u8 = 5;

const TOKEN_KINDS: [&str; 5] = ["input", "output", "reasoning", "cacheRead", "cacheWrite"];

/// The usage entries of one step: harness roles first, then the core's billed calls.
/// `step` is the step's entry of the harness summary.
fn step_usage(step: &Value, calls: &[(&CallKey, &Totals)]) -> Vec<Value> {
    let mut entries = Vec::new();
    for (role, totals) in step["byRole"].as_object().into_iter().flatten() {
        let aliases: BTreeSet<&str> = step["dispatches"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|dispatch| dispatch["role"]["name"] == role.as_str())
            .filter_map(|dispatch| dispatch["model"].as_str())
            .collect();
        // Two aliases for one role cannot be told apart in the totals, so the model is unknown.
        let alias = (aliases.len() == 1)
            .then(|| aliases.iter().next().copied())
            .flatten();
        let mut tokens = Map::new();
        for kind in TOKEN_KINDS {
            tokens.insert(kind.into(), totals[kind]["value"].clone());
        }
        entries.push(json!({
            "role": role,
            "source": "harness",
            "model": {"alias": alias, "resolved": null},
            "tokens": tokens,
            "tokensComplete": TOKEN_KINDS.iter().all(|kind| totals[*kind]["complete"] == true),
            "costUsd": totals["costUsd"],
        }));
    }
    for ((_, role, model), totals) in calls {
        entries.push(json!({
            "role": role,
            "source": "core",
            "model": {"alias": (!model.is_empty()).then_some(model), "resolved": null},
            "tokens": {"input": totals.tokens_in, "output": totals.tokens_out, "reasoning": null, "cacheRead": null, "cacheWrite": null},
            "tokensComplete": true,
            "costUsd": {"value": totals.cost_usd, "complete": totals.cost_complete},
        }));
    }
    entries
}

/// The repeat plan approvals that the log records, each with its cause and paths.
fn reapprovals(entries: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .filter(|entry| entry["event"] == "approval-reopened")
        .filter_map(|entry| {
            let paths: Vec<&str> = entry["paths"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(MAX_PATHS)
                .collect();
            Some(json!({"cause": entry["cause"].as_str()?, "paths": paths}))
        })
        .collect()
}

/// The state of the usage files, as the section names it.
fn usage_status(usage: &Value) -> &'static str {
    if usage.is_null() {
        "unreadable"
    } else if usage["harness"]["status"] == "not-recorded" {
        "not-recorded"
    } else {
        "recorded"
    }
}

/// One step of the section. `usage` is the run's usage summary, as `status` gives it.
fn step_json(
    stats: &StepStats,
    phase: u8,
    usage: &Value,
    core: Option<&BTreeMap<CallKey, Totals>>,
) -> Value {
    let agent = stats.wall_ms.zip(stats.core_ms).map(|(wall, core)| {
        wall.saturating_sub(stats.owner_wait_ms)
            .saturating_sub(core)
    });
    let calls: Vec<_> = core
        .into_iter()
        .flatten()
        .filter(|((step, _, _), _)| *step == stats.step)
        .collect();
    let entries = if usage.is_null() {
        Value::Null
    } else {
        json!(step_usage(&usage["harness"]["byStep"][&stats.step], &calls))
    };
    json!({
        "step": stats.step,
        "phase": phase,
        "wallMs": stats.wall_ms,
        "ownerWaitMs": stats.owner_wait_ms,
        "agentMs": agent,
        "coreMs": stats.core_ms,
        "refusals": stats.refusals,
        "rounds": stats.rounds.iter().map(|round| json!({"startedAt": round.started_at, "wallMs": round.wall_ms})).collect::<Vec<_>>(),
        "usage": entries,
    })
}

/// The `stats` section for a run whose log is `entries`, up to `now`. `None` when the log holds
/// no step of P1 to P5.
pub fn build(dir: &Path, entries: &[Value], st: &RunState, now: u64) -> Option<Value> {
    let usage = crate::run_usage::summary(dir, entries, st, now);
    let core = adlc_models::spend::by_call(&dir.join("spend.jsonl")).ok();
    let steps: Vec<Value> = timing::step_stats(entries, now)
        .iter()
        .filter_map(|stats| {
            let phase = adlc_signals::steps::phase(&stats.step).filter(|p| *p <= LAST_PHASE)?;
            Some(step_json(stats, phase, &usage, core.as_ref()))
        })
        .collect();
    if steps.is_empty() {
        return None;
    }
    Some(json!({
        "coveredUntil": COVERED_UNTIL,
        "usageStatus": usage_status(&usage),
        "steps": steps,
        "reapprovals": reapprovals(entries),
    }))
}

/// Takes the section into `st`, for the record. The core takes it once. After a feedback round
/// finishes the run again, the first section stays: it covers the steps up to the first finish.
/// A record that the core took back is not committed, so a later finish takes the section again.
pub(crate) fn refresh(st: &mut RunState, dir: &Path) {
    if st.stats.is_some() && st.decision_record.is_some() {
        return;
    }
    let Ok(log) = std::fs::read_to_string(dir.join("log.jsonl")) else {
        return;
    };
    let entries: Vec<Value> = log
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    st.stats = build(dir, &entries, st, crate::engine::now_millis());
}

/// A time as `1h 02m`, `6m 17s`, `5s` or `<1s`.
pub(crate) fn duration(ms: u64) -> String {
    if (1..1000).contains(&ms) {
        return "<1s".to_owned();
    }
    let seconds = ms / 1000;
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, m, _) => format!("{h}h {m:02}m"),
    }
}

/// A count as `48`, `12.5k` or `2.7M`.
pub(crate) fn count(value: u64) -> String {
    match value {
        0..=999 => value.to_string(),
        1_000..=999_999 => format!("{:.1}k", value as f64 / 1e3),
        _ => format!("{:.1}M", value as f64 / 1e6),
    }
}

/// A sum with the mark of a value that is not known.
#[derive(Default)]
struct Sum {
    value: u64,
    partial: bool,
}

impl Sum {
    fn add(&mut self, value: Option<u64>) {
        match value {
            Some(value) => self.value = self.value.saturating_add(value),
            None => self.partial = true,
        }
    }

    fn show(&self, text: impl FnOnce(u64) -> String) -> String {
        let shown = text(self.value);
        if self.partial {
            format!("≥ {shown}")
        } else {
            shown
        }
    }
}

/// One row of the table: the sums of the steps of one phase.
#[derive(Default)]
struct Row {
    wall: Sum,
    owner: Sum,
    core: Sum,
    input: Sum,
    output: Sum,
    cost: f64,
    cost_partial: bool,
    has_usage: bool,
    models: BTreeSet<String>,
    unnamed: bool,
}

impl Row {
    fn add(&mut self, step: &Value, status: &str) {
        self.wall.add(step["wallMs"].as_u64());
        self.owner.add(step["ownerWaitMs"].as_u64());
        self.core.add(step["coreMs"].as_u64());
        // Without the harness usage, or with an unreadable file, the sums are partial.
        if status != "recorded" {
            self.input.partial = true;
            self.output.partial = true;
            self.cost_partial = true;
        }
        let Some(entries) = step["usage"].as_array() else {
            return;
        };
        for entry in entries {
            self.has_usage = true;
            let token = |kind: &&str| entry["tokens"][*kind].as_u64().unwrap_or(0);
            let complete = entry["tokensComplete"] == true;
            let sums: [(&mut Sum, &[&str]); 2] = [
                (&mut self.input, &["input", "cacheRead", "cacheWrite"]),
                (&mut self.output, &["output", "reasoning"]),
            ];
            for (sum, kinds) in sums {
                sum.value = sum.value.saturating_add(kinds.iter().map(token).sum());
                sum.partial |= !complete;
            }
            self.cost += entry["costUsd"]["value"].as_f64().unwrap_or(0.0);
            self.cost_partial |= entry["costUsd"]["complete"] != true;
            match entry["model"]["alias"].as_str() {
                Some(alias) => {
                    self.models.insert(alias.to_owned());
                }
                None => self.unnamed = true,
            }
        }
    }

    fn cells(&self) -> [String; 6] {
        let time = [
            self.wall.show(duration),
            self.owner.show(duration),
            self.core.show(duration),
        ];
        let [wall, owner, core] = time;
        if !self.has_usage {
            let dash = || "–".to_owned();
            return [wall, owner, core, dash(), dash(), dash()];
        }
        let mut models: Vec<String> = self
            .models
            .iter()
            .map(|alias| plain(&one_line(alias, 60)))
            .collect();
        if self.unnamed {
            models.push("other".into());
        }
        let mark = if self.cost_partial { "≥ " } else { "" };
        [
            wall,
            owner,
            core,
            models.join(", "),
            format!("{} / {}", self.input.show(count), self.output.show(count)),
            format!("{mark}${:.2}", self.cost),
        ]
    }
}

/// The folded block for the description: one row per phase, no total, partial values marked.
/// Empty when the record has no section. `stats` is the record's `stats` value.
pub fn block(stats: &Value) -> String {
    let status = stats["usageStatus"].as_str().unwrap_or("unreadable");
    let mut rows: BTreeMap<u64, Row> = BTreeMap::new();
    for step in stats["steps"].as_array().into_iter().flatten() {
        let Some(phase) = step["phase"].as_u64() else {
            continue;
        };
        rows.entry(phase).or_default().add(step, status);
    }
    if rows.is_empty() {
        return String::new();
    }
    let mut text = format!(
        "<details><summary>{BLOCK_TITLE}</summary>\n\n| Phase | Wall | Owner wait | Core | Models | Tokens in / out | Cost |\n|---|---|---|---|---|---|---|\n"
    );
    for (phase, row) in &rows {
        let label = u8::try_from(*phase)
            .ok()
            .and_then(|number| adlc_signals::steps::phase_name(number).map(|name| (number, name)))
            .map_or_else(
                || format!("P{phase}"),
                |(number, name)| format!("P{number} {name}"),
            );
        let [wall, owner, core, models, tokens, cost] = row.cells();
        text.push_str(&format!(
            "| {label} | {wall} | {owner} | {core} | {models} | {tokens} | {cost} |\n"
        ));
    }
    text.push_str(
        "\nThe table covers the steps up to the finish of the run. The `pull-request` step and later fix rounds are not in it. Wall time includes the owner wait and the core time. In counts input and cache tokens. Out counts output and reasoning tokens. `≥` marks a partial value and `–` an unknown one.\n\n</details>\n",
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_counts_read_short() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(999), "<1s");
        assert_eq!(duration(61_000), "1m 01s");
        assert_eq!(duration(3_723_000), "1h 02m");
        assert_eq!(count(999), "999");
        assert_eq!(count(12_500), "12.5k");
        assert_eq!(count(2_700_000), "2.7M");
    }
}
