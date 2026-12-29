//! The run's measurements up to its finish: the `stats` section of the run record, and the
//! folded block in the pull request description that shows it (contract §7.2, "Run stats").
//!
//! The numbers come from the code that `status` uses: [`timing`] reads `log.jsonl`, and
//! [`run_usage`](crate::run_usage) reads `usage.jsonl` and `spend.jsonl`. This module only
//! arranges them. It holds no session id and no person's name.

use crate::host_load::{Sample, Samples};
use crate::pull_request_step::follow_ups::one_line;
use crate::pull_request_step::run_report::escape;
use crate::state::RunState;
use crate::timing::{self, StepStats};
use adlc_models::spend::{CallKey, Totals};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod parts;

/// The title of the folded block in the description.
pub(crate) const BLOCK_TITLE: &str = "ADLC run stats";
/// The most paths that one repeat approval lists.
const MAX_PATHS: usize = 20;

const TOKEN_KINDS: [&str; 5] = ["input", "output", "reasoning", "cacheRead", "cacheWrite"];

/// A usage entry with its defaults left out (contract §7.2, "Run stats"): `source` only for
/// `core`, `model` as the alias, `costUsd` as a number when it is complete, no
/// `tokensComplete` when it is true, and no token count that is zero or unknown.
fn usage_entry(
    role: &str,
    core: bool,
    alias: Option<&str>,
    cost: (Option<f64>, bool),
    tokens: Map<String, Value>,
    tokens_complete: bool,
    speed: Option<&Value>,
) -> Value {
    let mut entry = Map::new();
    entry.insert("role".into(), json!(role));
    if core {
        entry.insert("source".into(), json!("core"));
    }
    if let Some(alias) = alias {
        entry.insert("model".into(), json!(alias));
    }
    match cost {
        (Some(value), true) => {
            entry.insert("costUsd".into(), json!(value));
        }
        (value, _) => {
            entry.insert("costUsd".into(), json!({"value": value, "complete": false}));
        }
    }
    let tokens: Map<String, Value> = tokens
        .into_iter()
        .filter(|(_, count)| count.as_u64().is_some_and(|count| count > 0))
        .collect();
    entry.insert("tokens".into(), Value::Object(tokens));
    if !tokens_complete {
        entry.insert("tokensComplete".into(), json!(false));
    }
    if let Some(speed) = speed {
        entry.insert("speed".into(), speed.clone());
    }
    Value::Object(entry)
}

/// The usage entries of one step: harness roles first, then ADLC's billed calls.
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
        // A role with no dispatch, such as the main session, takes the one model that its
        // messages name.
        let named: Vec<&str> = totals["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let alias = match (aliases.len(), named.as_slice()) {
            (1, _) => aliases.iter().next().copied(),
            (0, [model]) => Some(*model),
            _ => None,
        };
        let mut tokens = Map::new();
        for kind in TOKEN_KINDS {
            tokens.insert(kind.into(), totals[kind]["value"].clone());
        }
        // Speed only for an entry that names one model: a sum over two models says nothing.
        let speed = (alias.is_some() && named.len() <= 1)
            .then(|| totals.get("speed"))
            .flatten()
            .filter(|speed| speed.is_object());
        entries.push(usage_entry(
            role,
            false,
            alias,
            (
                totals["costUsd"]["value"].as_f64(),
                totals["costUsd"]["complete"] == true,
            ),
            tokens,
            TOKEN_KINDS
                .iter()
                .all(|kind| totals[*kind]["complete"] == true),
            speed,
        ));
    }
    for ((_, role, model), totals) in calls {
        let mut tokens = Map::new();
        tokens.insert("input".into(), json!(totals.tokens_in));
        tokens.insert("output".into(), json!(totals.tokens_out));
        entries.push(usage_entry(
            role,
            true,
            (!model.is_empty()).then_some(model.as_str()),
            (Some(totals.cost_usd), totals.cost_complete),
            tokens,
            true,
            None,
        ));
    }
    entries
}

/// Readers of the `stats` section. Each one reads a record that ADLC wrote before it left
/// out the defaults, and a slim record (contract §7.2, "Run stats").
pub(crate) mod read {
    use serde_json::Value;

    /// The cost of a usage entry and whether it is complete: a number, or `{value, complete}`.
    pub(crate) fn cost(entry: &Value) -> (f64, bool) {
        match &entry["costUsd"] {
            Value::Number(value) => (value.as_f64().unwrap_or(0.0), true),
            other => (
                other["value"].as_f64().unwrap_or(0.0),
                other["complete"] == true,
            ),
        }
    }

    /// The model alias of a usage entry: a string, or `{alias, resolved}`.
    pub(crate) fn alias(entry: &Value) -> Option<&str> {
        entry["model"]
            .as_str()
            .or_else(|| entry["model"]["alias"].as_str())
    }

    /// Whether every token count of a usage entry is known. A slim entry leaves out `true`.
    pub(crate) fn tokens_complete(entry: &Value) -> bool {
        entry
            .get("tokensComplete")
            .is_none_or(|value| value == true)
    }

    /// The owner wait of a step. A slim step leaves out zero.
    pub(crate) fn owner_wait(step: &Value) -> Option<u64> {
        match step.get("ownerWaitMs") {
            None => Some(0),
            Some(value) => value.as_u64(),
        }
    }

    /// The number of rounds of a step. A slim step with one round has no `rounds`.
    pub(crate) fn rounds(step: &Value) -> u64 {
        step["rounds"]
            .as_array()
            .map_or(1, |rounds| rounds.len() as u64)
    }

    /// The ADLC time of a step. Run records made before the rename hold `coreMs`.
    pub(crate) fn adlc_ms(step: &Value) -> Option<u64> {
        step.get("adlcMs")
            .or_else(|| step.get("coreMs"))
            .and_then(Value::as_u64)
    }

    /// The ADLC builds that ran the run. Run records made before the rename hold `cores`.
    pub(crate) fn adlc_builds(stats: &Value) -> Option<&Value> {
        stats.get("adlcBuilds").or_else(|| stats.get("cores"))
    }
}

/// The repeat plan approvals that the log records, each with its cause and paths.
pub(crate) fn reapprovals(entries: &[Value]) -> Vec<Value> {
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

/// The signals that the run raised after a passing plan approval, each once with its first
/// reason, in the order the log records them (contract §5, "Signals after approval").
pub(crate) fn added_after_approval(entries: &[Value]) -> Vec<Value> {
    let mut added: Vec<Value> = Vec::new();
    for entry in entries
        .iter()
        .filter(|entry| entry["event"] == "signal-after-approval")
    {
        let Some(signal) = entry["signal"].as_str() else {
            continue;
        };
        if added.iter().any(|seen| seen["signal"] == signal) {
            continue;
        }
        let reason = one_line(entry["reason"].as_str().unwrap_or_default(), MAX_REASON);
        added.push(json!({"signal": signal, "reason": reason}));
    }
    added
}

/// The longest reason of a signal added after approval, in characters.
const MAX_REASON: usize = 160;

/// The "Added after approval" lines of the run report: one line for
/// each signal, with its id and its short reason. Empty when the run added none.
pub(crate) fn added_lines(stats: &Value) -> Vec<(String, String)> {
    stats["addedAfterApproval"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let signal = one_line(entry["signal"].as_str()?, 40);
            let reason = one_line(entry["reason"].as_str().unwrap_or_default(), MAX_REASON);
            Some((signal, reason))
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

/// The run conditions when `stats` opened its first round: the sample of the line that opened
/// it, from `host.jsonl` only (contract §7.2, "Run conditions").
fn start_sample<'a>(stats: &StepStats, samples: &'a Samples) -> Option<&'a Sample> {
    samples.at(stats.rounds.first()?.started_at, &stats.step)
}

/// The timing of one step, with its defaults left out, and its run conditions when known.
fn step_timing(stats: &StepStats, phase: u8, samples: &Samples) -> Map<String, Value> {
    let mut step = Map::new();
    step.insert("step".into(), json!(stats.step));
    step.insert("phase".into(), json!(phase));
    if let [round] = stats.rounds.as_slice() {
        step.insert("startedAt".into(), json!(round.started_at));
    }
    step.insert("wallMs".into(), json!(stats.wall_ms));
    if stats.owner_wait_ms > 0 {
        step.insert("ownerWaitMs".into(), json!(stats.owner_wait_ms));
    }
    step.insert("adlcMs".into(), json!(stats.adlc_ms));
    step.insert("buildMs".into(), json!(stats.build_ms));
    step.insert("testMs".into(), json!(stats.test_ms));
    if !stats.refusals.is_empty() {
        step.insert("refusals".into(), json!(stats.refusals));
    }
    if stats.rounds.len() > 1 {
        step.insert(
            "rounds".into(),
            stats
                .rounds
                .iter()
                .map(|round| json!({"startedAt": round.started_at, "wallMs": round.wall_ms}))
                .collect(),
        );
    }
    if let Some(start) = start_sample(stats, samples).and_then(Sample::conditions) {
        step.insert("conditions".into(), json!({ "start": start }));
    }
    step
}

/// One step of the section, with its defaults left out. `usage` is the run's usage summary, as
/// `status` gives it.
fn step_json(
    stats: &StepStats,
    phase: u8,
    usage: &Value,
    core: Option<&BTreeMap<CallKey, Totals>>,
    samples: &Samples,
) -> Value {
    let calls: Vec<_> = core
        .into_iter()
        .flatten()
        .filter(|((step, _, _), _)| *step == stats.step)
        .collect();
    let mut step = step_timing(stats, phase, samples);
    step.insert(
        "usage".into(),
        if usage.is_null() {
            Value::Null
        } else {
            json!(step_usage(&usage["harness"]["byStep"][&stats.step], &calls))
        },
    );
    Value::Object(step)
}

/// The steps of P1 to P5 in `entries`, each with its phase. The `pull-request` step, which
/// writes this section, is not in it.
fn phase_steps(entries: &[Value], now: u64) -> Vec<(StepStats, u8)> {
    timing::step_stats(entries, now)
        .into_iter()
        .filter(|stats| !adlc_signals::steps::TAIL.contains(&stats.step.as_str()))
        .filter_map(|stats| {
            let phase = adlc_signals::steps::phase(&stats.step)?;
            Some((stats, phase))
        })
        .collect()
}

/// The feedback rounds of the log, each with the timing of its steps of P1 to P5. A round that
/// is open at `now` runs to `now`.
fn feedback_rounds(entries: &[Value], now: u64, samples: &Samples) -> Vec<Value> {
    parts::feedback_rounds(entries, |lines| {
        phase_steps(lines, now)
            .iter()
            .map(|(stats, phase)| Value::Object(step_timing(stats, *phase, samples)))
            .collect()
    })
}

/// The unrounded load for each CPU at the start of each step that the `stats` section covers:
/// the steps up to the first feedback round and the steps of each round. A step without a
/// known ratio is left out. The run report page reads this, so it agrees with `conditions`.
pub(crate) fn start_loads(dir: &Path, entries: &[Value], now: u64) -> Vec<f64> {
    let samples = crate::host_load::read(dir);
    let starts = parts::round_starts(entries);
    let mut parts: Vec<&[Value]> = Vec::new();
    let mut from = 0;
    for &start in &starts {
        parts.push(&entries[from..start]);
        from = start + 1;
    }
    parts.push(&entries[from.min(entries.len())..]);
    parts
        .into_iter()
        .flat_map(|lines| phase_steps(lines, now))
        .filter_map(|(stats, _)| start_sample(&stats, &samples)?.load_per_cpu())
        .collect()
}

/// Whether the machine was under heavy load at the start of any step that the `stats` section
/// covers: a load of at least [`crate::dashboard::HEAVY_LOAD`] for each CPU (contract §7.2, "Run
/// conditions"). The run report page and the ADLC block of the description both read this.
pub(crate) fn heavy_load(dir: &Path) -> bool {
    let entries: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    start_loads(dir, &entries, crate::engine::now_millis())
        .into_iter()
        .any(|ratio| ratio >= crate::dashboard::HEAVY_LOAD)
}

/// The `stats` section for a run whose log is `entries`, up to `now`. `None` when the log holds
/// no step of P1 to P5 before its first feedback round. `steps` covers the log up to the first
/// feedback round, and `feedbackRounds` each round after it. `writer` is the adlc-next build that
/// takes the section, as run state's `writer` names it: with it, the section gets `adlcBuilds`.
pub fn build(
    dir: &Path,
    entries: &[Value],
    st: &RunState,
    now: u64,
    writer: Option<&Value>,
) -> Option<Value> {
    build_at(dir, entries, st, now, writer, None)
}

/// [`build`], with the repository root when known.
fn build_at(
    dir: &Path,
    entries: &[Value],
    st: &RunState,
    now: u64,
    writer: Option<&Value>,
    top: Option<&Path>,
) -> Option<Value> {
    let first = parts::round_starts(entries)
        .first()
        .copied()
        .unwrap_or(entries.len());
    let usage = crate::run_usage::summary(dir, &entries[..first], st, now);
    let core = adlc_models::spend::by_call(&dir.join("spend.jsonl")).ok();
    let samples = crate::host_load::read(dir);
    let steps: Vec<Value> = phase_steps(&entries[..first], now)
        .iter()
        .map(|(stats, phase)| step_json(stats, *phase, &usage, core.as_ref(), &samples))
        .collect();
    if steps.is_empty() {
        return None;
    }
    // The section leaves out `coveredUntil: "finish"`, `usageStatus: "recorded"` and each part
    // that is empty.
    let mut section = Map::new();
    let status = usage_status(&usage);
    if status != "recorded" {
        section.insert("usageStatus".into(), json!(status));
    }
    section.insert("steps".into(), json!(steps));
    let reapprovals = reapprovals(entries);
    if !reapprovals.is_empty() {
        section.insert("reapprovals".into(), json!(reapprovals));
    }
    let added = added_after_approval(entries);
    if !added.is_empty() {
        section.insert("addedAfterApproval".into(), json!(added));
    }
    let slow = slow_settings(entries);
    if !slow.is_empty() {
        section.insert("slowSettings".into(), json!(slow));
    }
    if let Some(work) = parts::retroactive(st) {
        section.insert("retroactive".into(), work);
    }
    if let Some(tests) = parts::base_tests(dir, entries, st, top) {
        section.insert("baseTests".into(), tests);
    }
    let findings = parts::findings(dir);
    if !findings.is_empty() {
        section.insert("findings".into(), json!(findings));
    }
    set_rounds(&mut section, dir, entries, st, now);
    set_adlc_builds(&mut section, entries, writer);
    set_repeats(&mut section, entries, st);
    section.insert("classic".into(), crate::stats::classic_path_in(dir));
    Some(Value::Object(section))
}

/// Sets `repeats` of `section` from the commands of the log entries of the run.
fn set_repeats(section: &mut Map<String, Value>, entries: &[Value], st: &RunState) {
    let repeats = crate::stats::repeats_in(&st.run, entries);
    section.insert(
        "repeats".into(),
        json!(
            repeats
                .iter()
                .map(crate::stats::Repeat::to_json)
                .collect::<Vec<_>>()
        ),
    );
}

/// Sets `adlcBuilds` of `section` from the log, when the writer names the build that takes it.
fn set_adlc_builds(section: &mut Map<String, Value>, entries: &[Value], core: Option<&Value>) {
    if let Some(core) = core {
        section.insert(
            "adlcBuilds".into(),
            json!(parts::adlc_builds(entries, core)),
        );
    }
}

/// The `stats` section that a record holds, after a later finish of the run: `section` with
/// its `feedbackRounds` and `adlcBuilds` taken from the log again. The steps up to the first finish
/// stay.
pub fn after_round(
    mut section: Map<String, Value>,
    dir: &Path,
    entries: &[Value],
    st: &RunState,
    now: u64,
    core: Option<&Value>,
) -> Value {
    set_rounds(&mut section, dir, entries, st, now);
    set_adlc_builds(&mut section, entries, core);
    set_repeats(&mut section, entries, st);
    Value::Object(section)
}

/// Sets `feedbackRounds` of `section` from the log, and leaves it out when the log has no
/// round. A round that holds its usage in `section` stays as it is. The last round finishes
/// now, so it takes its usage: the harness messages of its steps, and ADLC's calls of its
/// steps that `section` does not hold yet. Spend lines have no time, so ADLC counts a
/// call by its step, role and model.
fn set_rounds(
    section: &mut Map<String, Value>,
    dir: &Path,
    entries: &[Value],
    st: &RunState,
    now: u64,
) {
    let mut rounds = feedback_rounds(entries, now, &crate::host_load::read(dir));
    let previous = section
        .remove("feedbackRounds")
        .and_then(|rounds| match rounds {
            Value::Array(rounds) => Some(rounds),
            _ => None,
        })
        .unwrap_or_default();
    let last_index = rounds.len().saturating_sub(1);
    for (index, (round, old)) in rounds.iter_mut().zip(previous).enumerate() {
        // A round with a complete cost keeps it. The last round takes a partial cost again at
        // this finish, because a usage report can arrive after the earlier finish.
        let complete = old["costUsd"].is_number();
        if old["round"] == round["round"]
            && old.get("costUsd").is_some()
            && (complete || index < last_index)
        {
            *round = old;
        }
    }
    let starts = parts::round_starts(entries);
    let core = adlc_models::spend::by_call(&dir.join("spend.jsonl")).ok();
    for index in 0..rounds.len() {
        if rounds[index].get("costUsd").is_some() {
            continue;
        }
        let Some(&start) = starts.get(index) else {
            continue;
        };
        let end = starts.get(index + 1).copied().unwrap_or(entries.len());
        let held = held_core_calls(section, &rounds[..index]);
        let usage = crate::run_usage::summary_from(
            dir,
            &entries[start + 1..end],
            st,
            now,
            entries[start]["ts"].as_u64(),
        );
        let calls = core.clone().map(|core| new_calls(core, &held));
        round_usage(&mut rounds[index], &usage, calls);
    }
    if !rounds.is_empty() {
        section.insert("feedbackRounds".into(), json!(rounds));
    }
}

/// ADLC's calls that the steps of `section` and `rounds` hold: input and output tokens and
/// cost, by step, role and model.
fn held_core_calls(section: &Map<String, Value>, rounds: &[Value]) -> BTreeMap<CallKey, Totals> {
    let steps = section
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .chain(
            rounds
                .iter()
                .flat_map(|round| round["steps"].as_array().into_iter().flatten()),
        );
    let mut held = BTreeMap::<CallKey, Totals>::new();
    for step in steps {
        let name = step["step"].as_str().unwrap_or_default();
        for entry in step["usage"].as_array().into_iter().flatten() {
            if entry["source"] != "core" {
                continue;
            }
            let role = entry["role"].as_str().unwrap_or_default();
            let model = read::alias(entry).unwrap_or_default();
            let totals = held
                .entry((name.to_owned(), role.to_owned(), model.to_owned()))
                .or_default();
            totals.tokens_in += entry["tokens"]["input"].as_u64().unwrap_or(0);
            totals.tokens_out += entry["tokens"]["output"].as_u64().unwrap_or(0);
            totals.cost_usd += read::cost(entry).0;
        }
    }
    held
}

/// ADLC's calls of `all` beyond those that `held` counts. A call with nothing new is left
/// out.
fn new_calls(
    all: BTreeMap<CallKey, Totals>,
    held: &BTreeMap<CallKey, Totals>,
) -> BTreeMap<CallKey, Totals> {
    all.into_iter()
        .filter_map(|(key, mut totals)| {
            if let Some(old) = held.get(&key) {
                totals.tokens_in = totals.tokens_in.saturating_sub(old.tokens_in);
                totals.tokens_out = totals.tokens_out.saturating_sub(old.tokens_out);
                totals.cost_usd = nano((totals.cost_usd - old.cost_usd).max(0.0));
            }
            (totals.tokens_in > 0 || totals.tokens_out > 0 || totals.cost_usd > 0.0)
                .then_some((key, totals))
        })
        .collect()
}

/// A cost in dollars to the nearest nano-dollar, so that a sum or a difference of costs leaves
/// no rounding noise.
fn nano(cost: f64) -> f64 {
    (cost * 1e9).round() / 1e9
}

/// Adds `usage` to each step of `round`, and the sum of their cost as the round's `costUsd`.
/// `usage` is the harness summary of the round, `Null` when a usage file is unreadable.
fn round_usage(round: &mut Value, usage: &Value, core: Option<BTreeMap<CallKey, Totals>>) {
    let mut cost = 0.0;
    let mut complete = !usage.is_null() && usage_status(usage) == "recorded";
    for step in round["steps"].as_array_mut().into_iter().flatten() {
        let name = step["step"].as_str().unwrap_or_default().to_owned();
        if usage.is_null() {
            step["usage"] = Value::Null;
            continue;
        }
        let calls: Vec<_> = core
            .iter()
            .flatten()
            .filter(|((step, _, _), _)| *step == name)
            .collect();
        let entries = step_usage(&usage["harness"]["byStep"][&name], &calls);
        for entry in &entries {
            let (value, known) = read::cost(entry);
            cost += value;
            complete &= known;
        }
        step["usage"] = json!(entries);
    }
    let cost = nano(cost);
    round["costUsd"] = if complete {
        json!(cost)
    } else {
        json!({"value": cost, "complete": false})
    };
}

/// The log event that names the settings that can add time to the run.
pub(crate) const SLOW_SETTINGS_EVENT: &str = "slow-settings";

/// The settings that can add time to a run and were on for it, from the last
/// `slow-settings` line of the log. Each has `key` and `level`.
fn slow_settings(entries: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .rev()
        .find(|entry| entry["event"] == SLOW_SETTINGS_EVENT)
        .and_then(|entry| entry["settings"].as_array())
        .into_iter()
        .flatten()
        .filter(|setting| setting["key"].is_string() && setting["level"].is_string())
        .map(|setting| json!({"key": setting["key"], "level": setting["level"]}))
        .collect()
}

/// The settings that can add time to the run in `dir`, with the level that the run used:
/// `planReview.diagram` and `pullRequest.artifacts` when they are not `off`.
pub(crate) fn enabled_slow_settings(
    repo: &crate::git::Repo,
    st: &RunState,
    dir: &Path,
) -> Vec<Value> {
    use crate::settings::ArtifactsLevel;
    let diagram = crate::plan_diagram::level(repo, st);
    let personal = crate::settings::Settings::load_for_run(st.eval)
        .ok()
        .and_then(|settings| settings.pull_request_artifacts);
    let artifacts = crate::pull_request_step::artifacts::level(&repo.top, dir, personal, st.eval)
        .unwrap_or_default();
    [
        ("planReview.diagram", diagram),
        ("pullRequest.artifacts", artifacts),
    ]
    .into_iter()
    .filter(|(_, level)| *level != ArtifactsLevel::Off)
    .map(|(key, level)| json!({"key": key, "level": level.as_str()}))
    .collect()
}

/// Logs the settings that can add time to the run, so `stats` keeps them. Logs nothing when
/// none is on.
pub(crate) fn log_slow_settings(repo: &crate::git::Repo, st: &RunState, dir: &Path) {
    let settings = enabled_slow_settings(repo, st, dir);
    if settings.is_empty() {
        return;
    }
    let _ = crate::state::append_log(
        dir,
        &json!({"ts": crate::engine::now_millis(), "event": SLOW_SETTINGS_EVENT, "settings": settings}),
    );
}

/// Takes the section into `st`, for the record. ADLC takes it once, when the run first
/// finishes, with the planned scope of the checkout at `top`. After a feedback round finishes
/// the run again, the first section stays: it covers the steps up to the first finish. Only
/// its `feedbackRounds` follow the log. A record that ADLC took back is not committed, so
/// a later finish takes the section again.
pub(crate) fn refresh(st: &mut RunState, dir: &Path, top: &Path) {
    let Ok(log) = std::fs::read_to_string(dir.join("log.jsonl")) else {
        return;
    };
    let entries: Vec<Value> = log
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let now = crate::engine::now_millis();
    let core = crate::writer::Writer::current().json();
    let core = Some(&core);
    if st.run_record.is_some()
        && matches!(st.stats, Some(Value::Object(_)))
        && let Some(Value::Object(section)) = st.stats.take()
    {
        st.stats = Some(after_round(section, dir, &entries, st, now, core));
        return;
    }
    let scope = parts::read_scope(top, dir, st);
    st.stats = build_at(dir, &entries, st, now, core, Some(top));
    if let Some(Value::Object(section)) = st.stats.as_mut()
        && let Some(scope) = scope
    {
        section.insert("scope".into(), scope);
    }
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
        crate::lower_bound::mark(text(self.value), !self.partial)
    }
}

/// One row of the table: the sums of the steps of one phase.
#[derive(Default)]
struct Row {
    wall: Sum,
    owner: Sum,
    core: Sum,
    has_usage: bool,
    /// Input and output tokens of each named model. They only pick the main model of the row.
    models: BTreeMap<String, u64>,
    unnamed: bool,
}

impl Row {
    fn add(&mut self, step: &Value) {
        self.wall.add(step["wallMs"].as_u64());
        self.owner.add(read::owner_wait(step));
        self.core.add(read::adlc_ms(step));
        let Some(entries) = step["usage"].as_array() else {
            return;
        };
        for entry in entries {
            self.has_usage = true;
            let tokens: u64 = ["input", "cacheRead", "cacheWrite", "output", "reasoning"]
                .iter()
                .map(|kind| entry["tokens"][*kind].as_u64().unwrap_or(0))
                .fold(0, u64::saturating_add);
            match read::alias(entry) {
                Some(alias) => {
                    let used = self.models.entry(alias.to_owned()).or_default();
                    *used = used.saturating_add(tokens);
                }
                None => self.unnamed = true,
            }
        }
    }

    /// The model that used the most tokens in the row, without its provider path: the part
    /// after the last `/`. A tie goes to the first name. `other` when no entry names a model.
    fn main_model(&self) -> String {
        let main = self
            .models
            .iter()
            .fold(None::<(&String, u64)>, |best, (alias, tokens)| match best {
                Some((_, most)) if most >= *tokens => best,
                _ => Some((alias, *tokens)),
            });
        match main {
            Some((alias, _)) => {
                let name = alias.rsplit('/').next().unwrap_or(alias);
                escape(&one_line(name, 60))
            }
            None if self.unnamed => "other".into(),
            None => "–".into(),
        }
    }

    fn cells(&self) -> [String; 4] {
        let model = if self.has_usage {
            self.main_model()
        } else {
            "–".to_owned()
        };
        [
            self.wall.show(duration),
            self.owner.show(duration),
            self.core.show(duration),
            model,
        ]
    }
}

/// The sums of the time of every step of the section: the steps up to the first finish and the
/// steps of each later feedback round. `(wall, owner wait)`.
fn total_time(stats: &Value) -> (Sum, Sum) {
    let mut wall = Sum::default();
    let mut owner = Sum::default();
    let rounds = stats["feedbackRounds"].as_array().into_iter().flatten();
    let steps = stats["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(rounds.flat_map(|round| round["steps"].as_array().into_iter().flatten()));
    for step in steps {
        wall.add(step["wallMs"].as_u64());
        owner.add(read::owner_wait(step));
    }
    (wall, owner)
}

/// The line that sums up the run's time, such as `⏱️ Duration: 2h 41m machine + 1h 28m waiting
/// for you = 4h 09m total`. Machine time is the wall time less the owner wait. `None` when the
/// section has no step. The text is plain: it holds no markup.
pub(crate) fn duration_line(stats: &Value) -> Option<String> {
    let has_step = stats["steps"]
        .as_array()
        .is_some_and(|steps| !steps.is_empty());
    if !has_step {
        return None;
    }
    let (wall, owner) = total_time(stats);
    let machine = Sum {
        value: wall.value.saturating_sub(owner.value),
        partial: wall.partial || owner.partial,
    };
    Some(format!(
        "⏱️ Duration: {} machine + {} waiting for you = {} total",
        machine.show(duration),
        owner.show(duration),
        wall.show(duration)
    ))
}

/// The run report's sections for the stats: "Run time", with the duration line, one row per
/// phase and the feedback rounds, then "Review", with the review findings by reviewer and the
/// planned scope, then "Added after approval" when the run raised a signal after the plan
/// approval. Partial values are marked. The first two are empty when the section has no step.
/// `stats` is the record's `stats` value. Its `slowSettings` are the settings that added work to
/// the run.
pub fn block(stats: &Value) -> String {
    block_linked(stats, &|_| None, None)
}

/// [`block`], with each file that a reason of "Added after approval" names linked when `link`
/// gives the address of the file at the certified commit. `note` is a line that shows right below
/// the duration line, such as the note about a busy machine.
pub(crate) fn block_linked(
    stats: &Value,
    link: &dyn Fn(&str) -> Option<String>,
    note: Option<&str>,
) -> String {
    let mut rows: BTreeMap<u64, Row> = BTreeMap::new();
    let mut total = Row::default();
    for step in stats["steps"].as_array().into_iter().flatten() {
        // The phase comes from the step id through the current table, so records saved
        // under an earlier table show current phases. The stored phase is for unknown ids.
        let Some(phase) = step["step"]
            .as_str()
            .and_then(adlc_signals::steps::phase)
            .map(u64::from)
            .or_else(|| step["phase"].as_u64())
        else {
            continue;
        };
        rows.entry(phase).or_default().add(step);
        total.add(step);
    }
    let Some(line) = duration_line(stats).filter(|_| !rows.is_empty()) else {
        return added_html(stats, link);
    };
    let mut text = format!(
        "<section><h2>⏱️ Run time</h2><p>{}</p>{}<div class=\"table\"><table><thead><tr><th>Phase</th><th class=\"num\">Wall</th><th class=\"num\">Waiting for you</th><th class=\"num\">Core</th><th>Model</th></tr></thead><tbody>",
        escape(&line),
        note.map_or_else(String::new, |note| format!(
            "<p class=\"note\">{}</p>",
            escape(note)
        ))
    );
    for (phase, row) in &rows {
        let label = u8::try_from(*phase)
            .ok()
            .and_then(|number| adlc_signals::steps::phase_name(number).map(|name| (number, name)))
            .map_or_else(
                || format!("P{phase}"),
                |(number, name)| format!("P{number} {name}"),
            );
        let [wall, owner, core, model] = row.cells();
        // The model cell is escaped already; the other cells hold marks such as `<1s`.
        let [wall, owner, core] = [wall, owner, core].map(|c| escape(&c));
        text.push_str(&format!(
            "<tr><td>{}</td><td class=\"num\">{wall}</td><td class=\"num\">{owner}</td><td class=\"num\">{core}</td><td>{model}</td></tr>",
            escape(&label)
        ));
    }
    text.push_str("</tbody>");
    // With more than one phase, a total row sums each column. It names no model.
    if rows.len() > 1 {
        let [wall, owner, core, _] = total.cells();
        let [wall, owner, core] = [wall, owner, core].map(|c| escape(&c));
        text.push_str(&format!(
            "<tfoot><tr><td>Total</td><td class=\"num\">{wall}</td><td class=\"num\">{owner}</td><td class=\"num\">{core}</td><td></td></tr></tfoot>"
        ));
    }
    text.push_str("</table></div>");
    let slow: Vec<String> = stats["slowSettings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|setting| {
            let key = setting["key"].as_str()?;
            let level = setting["level"].as_str()?;
            let meter = crate::settings::ArtifactsLevel::parse(level)
                .map(|level| format!("{} ", level.meter()))
                .unwrap_or_default();
            Some(format!(
                "<code>{}</code> {}{}",
                escape(&one_line(key, 60)),
                meter,
                escape(&one_line(level, 20))
            ))
        })
        .collect();
    if !slow.is_empty() {
        text.push_str(&format!(
            "<p class=\"muted\">Settings that added time: {}.</p>",
            slow.join(", ")
        ));
    }
    text.push_str(&rounds_html(stats));
    let work = &stats["retroactive"];
    if work.is_object() {
        let mut line = "Retroactive run".to_owned();
        if let Some(commits) = work["commits"].as_u64() {
            line.push_str(&format!(": {commits} commits"));
        }
        if let Some(intent) = work["intent"].as_str() {
            line.push_str(&format!(
                ", intent from <code>{}</code>",
                escape(&one_line(intent, 40))
            ));
        }
        text.push_str(&format!("<p class=\"muted\">{line}.</p>"));
    }
    text.push_str("</section>");
    text.push_str(&added_html(stats, link));
    text
}

/// The "Added after approval" section: one line for each signal that the run raised after
/// the plan approval, with its id and its short reason. Empty when the run added none.
fn added_html(stats: &Value, link: &dyn Fn(&str) -> Option<String>) -> String {
    let items: String = added_lines(stats)
        .iter()
        .map(|(signal, reason)| {
            if reason.is_empty() {
                format!("<li><code>{}</code></li>", escape(signal))
            } else {
                format!(
                    "<li><code>{}</code>: {}</li>",
                    escape(signal),
                    linked_reason(reason, link)
                )
            }
        })
        .collect();
    if items.is_empty() {
        return items;
    }
    format!(
        "<section><h2>➕ Added after approval</h2><p class=\"muted\">The plan approval carries over. These signals only added their steps.</p><ul>{items}</ul></section>"
    )
}

/// `reason` as HTML. When the reason names files, `a.rs, b.rs, 2 more`, each file that `link`
/// finds is a link to the file at the certified commit. Any other part stays text.
fn linked_reason(reason: &str, link: &dyn Fn(&str) -> Option<String>) -> String {
    reason
        .split(", ")
        .map(
            |part| match link(part).filter(|url| url.starts_with("https://")) {
                Some(url) => format!("<a href=\"{}\">{}</a>", escape(&url), escape(part)),
                None => escape(part),
            },
        )
        .collect::<Vec<_>>()
        .join(", ")
}

/// A count of a stats part, or 0 when it is left out.
fn n(value: &Value, key: &str) -> u64 {
    value[key].as_u64().unwrap_or(0)
}

/// The table of the feedback rounds, or empty when the section has none.
fn rounds_html(stats: &Value) -> String {
    let mut rows = String::new();
    for round in stats["feedbackRounds"].as_array().into_iter().flatten() {
        let mut wall = Sum::default();
        let mut owner = Sum::default();
        let mut core = Sum::default();
        for step in round["steps"].as_array().into_iter().flatten() {
            wall.add(step["wallMs"].as_u64());
            owner.add(read::owner_wait(step));
            core.add(read::adlc_ms(step));
        }
        let items: Vec<String> = round["items"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(kind, count)| {
                format!(
                    "{} {}",
                    count.as_u64().unwrap_or(0),
                    escape(&one_line(kind, 40))
                )
            })
            .collect();
        let source = escape(&one_line(round["source"].as_str().unwrap_or("–"), 40));
        rows.push_str(&format!(
            "<tr><td class=\"num\">{}</td><td>{source}</td><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
            n(round, "round"),
            items.join(", "),
            n(round, "adopted"),
            escape(&wall.show(duration)),
            escape(&owner.show(duration)),
            escape(&core.show(duration))
        ));
    }
    if rows.is_empty() {
        return rows;
    }
    format!(
        "<h3>Feedback rounds</h3><div class=\"table\"><table><thead><tr><th class=\"num\">Round</th><th>Source</th><th>Items</th><th class=\"num\">Adopted commits</th><th class=\"num\">Wall</th><th class=\"num\">Waiting for you</th><th class=\"num\">Core</th></tr></thead><tbody>{rows}</tbody></table></div>"
    )
}

/// The "Review" section: a funnel from the finding counts to their outcomes and a tag for
/// each reviewer with its own outcome. A tag turns red when that reviewer left a finding not
/// fixed, and amber when it left a follow-up. With more than one review round, a tag names the
/// rounds of its step, such as `R2`. When no reviewer raised anything, the funnel is only the
/// "nothing to fix" card. Empty when no reviewer ran. The run report shows it right after
/// Follow-ups.
pub fn review(stats: &Value) -> String {
    let mut totals = [0u64; 5];
    // The tag of each reviewer of each review step, in the order that the stats list them.
    let mut tags = String::new();
    let mut any = false;
    for step in stats["findings"].as_array().into_iter().flatten() {
        let rounds = n(step, "rounds");
        for reviewer in step["reviewers"].as_array().into_iter().flatten() {
            any = true;
            let id = escape(&one_line(reviewer["id"].as_str().unwrap_or_default(), 40));
            let counts = ["raised", "confirmed", "dismissed", "notFixed", "followUps"]
                .map(|key| n(reviewer, key));
            for (total, count) in totals.iter_mut().zip(counts) {
                *total += count;
            }
            tags.push_str(&reviewer_tag(&id, counts, rounds));
        }
    }
    if !any {
        return String::new();
    }
    let [raised, confirmed, dismissed, not_fixed, follow_ups] = totals;
    let fixed = confirmed.saturating_sub(not_fixed);
    let mut text = String::from("<section><h2>🔍 Review</h2><div class=\"funnel\">");
    if raised == 0 {
        text.push_str(
            "<div class=\"stage\"><b class=\"ok\">✓</b><span>nothing to fix</span></div>",
        );
    } else {
        text.push_str(&format!(
            "<div class=\"stage\"><b>{raised}</b><span>raised</span></div><div class=\"arrow\">→</div>"
        ));
        let fixed_tone = if fixed > 0 { "ok" } else { "muted" };
        text.push_str(&format!(
            "<div class=\"stage\"><b class=\"{fixed_tone}\">{fixed}</b><span>fixed</span></div>"
        ));
        for (count, class, label) in [
            (dismissed, "muted", "dismissed"),
            (not_fixed, "bad", "not fixed"),
            (follow_ups, "warn", "follow-up"),
        ] {
            if count > 0 {
                text.push_str(&format!(
                    "<div class=\"stage\"><b class=\"{class}\">{count}</b><span>{label}</span></div>"
                ));
            }
        }
    }
    text.push_str("</div><div class=\"lbl\">Reviewed by</div>");
    text.push_str(&tags);
    text.push_str("</section>");
    text
}

/// One reviewer's tag: `✓ security` when it raised nothing, else its raised count and what
/// became of the findings, such as `correctness 2 → 1 fixed · 1 dismissed`. `id` is escaped;
/// `counts` are raised, confirmed, dismissed, not fixed and follow-ups. A step with more than
/// one review round adds its round label, such as `R2`.
fn reviewer_tag(id: &str, counts: [u64; 5], rounds: u64) -> String {
    let [raised, confirmed, dismissed, not_fixed, follow_ups] = counts;
    let round = if rounds > 1 {
        format!(" <span class=\"r\">R{rounds}</span>")
    } else {
        String::new()
    };
    if raised == 0 {
        return format!("<span class=\"pill ok\">✓ {id}{round}</span>");
    }
    let fixed = confirmed.saturating_sub(not_fixed);
    let outcomes: Vec<String> = [
        (fixed, "fixed", "fixed"),
        (dismissed, "dismissed", "dismissed"),
        (not_fixed, "not fixed", "not fixed"),
        (follow_ups, "follow-up", "follow-ups"),
    ]
    .into_iter()
    .filter(|(count, _, _)| *count > 0)
    .map(|(count, one, many)| format!("{count} {}", if count == 1 { one } else { many }))
    .collect();
    let tone = if not_fixed > 0 {
        " bad"
    } else if follow_ups > 0 {
        " warn"
    } else {
        ""
    };
    let outcome = if outcomes.is_empty() {
        String::new()
    } else {
        format!(" → {}", outcomes.join(" · "))
    };
    format!(
        "<span class=\"pill{tone}\">{id} <span class=\"c\">{raised}</span>{outcome}{round}</span>"
    )
}

/// The planned scope line from the stats: how many files changed and how many are outside
/// the planned scope. Empty when the stats hold no scope. The run report shows it in place
/// of the change statistics strip when the page has no detail.
pub fn scope_line(stats: &Value) -> String {
    let scope = &stats["scope"];
    if scope.is_object() {
        format!(
            "<p class=\"muted\">Changed files: {}, outside the planned scope: {}.</p>",
            n(scope, "changed"),
            n(scope, "unplanned")
        )
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_of_an_added_signal_links_to_its_page() {
        let stats = json!({"addedAfterApproval": [
            {"signal": "trust-root-change", "reason": ".github/a.yml, gone.rs, 2 more"},
        ]});
        let link =
            |path: &str| (path == ".github/a.yml").then(|| "https://example.test/a".to_owned());
        let html = block_linked(&stats, &link, None);
        assert!(
            html.contains(
                "<code>trust-root-change</code>: <a href=\"https://example.test/a\">.github/a.yml</a>, gone.rs, 2 more"
            ),
            "{html}"
        );
    }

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
