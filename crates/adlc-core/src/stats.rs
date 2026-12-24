//! The read-only `adlc-next stats` (contract §7.1): cost and yield per judgment check, and
//! time and repeats per step.
//!
//! It reads the spend lines (§7.4) and `log.jsonl` of every run folder under
//! `<git common dir>/adlc-next/runs` and `<git common dir>/adlc-next/archive`, and each run's
//! premortem cover record. It writes nothing and calls no model.

use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The folders under `<git common dir>/adlc-next` that hold run folders.
pub const RUN_ROOTS: [&str; 2] = ["runs", "archive"];

/// The check whose items a builder's cover record marks as acted on.
pub const COVERED_CHECK: &str = "premortem";

/// The longest check id that `stats` accepts.
const MAX_CHECK_ID: usize = 64;

/// Cost and yield of one judgment check across runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub check: String,
    /// Run folders with at least one line of this check.
    pub runs: u64,
    pub calls: u64,
    /// The sum of the known costs.
    pub cost_usd: f64,
    /// False when a line has no known cost.
    pub cost_complete: bool,
    /// The sum of the items of usable replies.
    pub items: u64,
    /// Calls whose reply was unusable: `items` is `null`.
    pub unusable: u64,
    /// The covered items of the cover records. `None` for a check without cover records, or
    /// when a run of the check has items and no valid cover record.
    pub acted_on: Option<u64>,
    /// Runs of the check whose items have no valid cover record.
    pub unrecorded: u64,
}

impl Row {
    fn to_json(&self) -> Value {
        json!({
            "check": self.check,
            "runs": self.runs,
            "calls": self.calls,
            "costUsd": self.cost_usd,
            "costComplete": self.cost_complete,
            "items": self.items,
            "unusable": self.unusable,
            "actedOn": self.acted_on,
            "unrecorded": self.unrecorded,
        })
    }
}

/// One run folder's spend file: a label for messages, and its text.
pub struct RunSpend {
    /// The run folder, such as `runs/T-…`.
    pub run: String,
    /// The file to name in a refusal.
    pub file: PathBuf,
    pub text: String,
    /// What the run's premortem cover record says.
    pub cover: Cover,
}

/// What one run folder records about the premortem items that its builder covered.
#[derive(Debug, Clone, PartialEq)]
pub enum Cover {
    /// The number of covered items. 0 when the run accepted no item.
    Covered(u64),
    /// The run accepted items, or its items cannot be read, and it has no valid cover record.
    Unrecorded,
}

impl Cover {
    /// The cover state of a run folder.
    pub fn of(dir: &Path) -> Self {
        crate::premortem_step::acted_on(dir).map_or(Cover::Unrecorded, Cover::Covered)
    }
}

/// One spend line, as `stats` reads it.
struct Line {
    cost_usd: Option<f64>,
    /// The check id and its items, for a line of a judgment check.
    check: Option<(String, Option<u64>)>,
}

fn check_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_CHECK_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Reads one spend line. `None` when it does not hold the fields of §7.4.
fn parse_line(text: &str) -> Option<Line> {
    let entry: Value = serde_json::from_str(text).ok()?;
    let entry = entry.as_object()?;
    entry.get("step")?.as_str()?;
    entry.get("tokens_in")?.as_u64()?;
    entry.get("tokens_out")?.as_u64()?;
    let cost_usd = match entry.get("cost_usd")? {
        Value::Null => None,
        value => Some(value.as_f64().filter(|n| n.is_finite() && *n >= 0.0)?),
    };
    let check = match (entry.get("check"), entry.get("items")) {
        (None, None) => None,
        (Some(id), Some(items)) => {
            let id = id.as_str().filter(|id| check_id_ok(id))?;
            let items = match items {
                Value::Null => None,
                value => Some(value.as_u64()?),
            };
            Some((id.to_string(), items))
        }
        // A check line has both fields, or neither.
        _ => return None,
    };
    Some(Line { cost_usd, check })
}

fn bad_line(file: &Path, line: usize) -> Refusal {
    let file = crate::path_text::run_path(file);
    Refusal::new(
        "stats-bad-spend",
        format!(
            "Line {line} of {} is not a valid spend line.",
            file.display()
        ),
        format!(
            "Restore {} from a known good copy, or move its run folder out of the adlc-next folder, then run adlc-next stats again.",
            file.display()
        ),
    )
}

/// Sums the lines of judgment checks, one row per check id, sorted by id. Lines without a
/// check count in no row. The first line that is not valid refuses and names its file.
pub fn tally(spends: &[RunSpend]) -> Result<Vec<Row>, Refusal> {
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for spend in spends {
        let mut seen = std::collections::BTreeSet::new();
        for (index, text) in spend.text.split_terminator('\n').enumerate() {
            let line = parse_line(text).ok_or_else(|| bad_line(&spend.file, index + 1))?;
            let Some((id, items)) = line.check else {
                continue;
            };
            let row = rows.entry(id.clone()).or_insert_with(|| Row {
                check: id.clone(),
                runs: 0,
                calls: 0,
                cost_usd: 0.0,
                cost_complete: true,
                items: 0,
                unusable: 0,
                acted_on: (id == COVERED_CHECK).then_some(0),
                unrecorded: 0,
            });
            if seen.insert(id.clone()) {
                row.runs += 1;
                if id == COVERED_CHECK {
                    match spend.cover {
                        Cover::Covered(n) => {
                            row.acted_on = row.acted_on.and_then(|sum| sum.checked_add(n));
                        }
                        Cover::Unrecorded => row.unrecorded += 1,
                    }
                }
            }
            row.calls += 1;
            match line.cost_usd {
                Some(cost) => row.cost_usd += cost,
                None => row.cost_complete = false,
            }
            match items {
                Some(items) => {
                    row.items = row
                        .items
                        .checked_add(items)
                        .ok_or_else(|| bad_line(&spend.file, index + 1))?;
                }
                None => row.unusable += 1,
            }
            if !row.cost_usd.is_finite() {
                return Err(bad_line(&spend.file, index + 1));
            }
        }
    }
    // A missing or unreadable cover record fails closed: the row shows no count.
    for row in rows.values_mut() {
        if row.unrecorded > 0 {
            row.acted_on = None;
        }
    }
    Ok(rows.into_values().collect())
}

fn unreadable(path: &Path, why: &str) -> Refusal {
    Refusal::new(
        "stats-unreadable",
        format!("Cannot read {}: {why}.", path.display()),
        format!(
            "Make {} a real, readable folder or file, or move it out of the adlc-next folder, then run adlc-next stats again.",
            path.display()
        ),
    )
}

/// The run folders under the adlc-next folder, sorted by root and name: a label such as
/// `runs/T-1`, and the folder. A missing root adds nothing. A link refuses: `stats` reads only
/// real folders and files under the adlc-next folder.
fn run_folders(common_dir: &Path) -> Result<Vec<(String, PathBuf)>, Refusal> {
    let base = common_dir.join("adlc-next");
    let mut folders = Vec::new();
    for root in RUN_ROOTS {
        let dir = base.join(root);
        match std::fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(unreadable(&dir, &e.to_string())),
            Ok(meta) if !meta.is_dir() => return Err(unreadable(&dir, "not a real folder")),
            Ok(_) => {}
        }
        let entries = std::fs::read_dir(&dir).map_err(|e| unreadable(&dir, &e.to_string()))?;
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| unreadable(&dir, &e.to_string()))?;
            let file_type = entry
                .file_type()
                .map_err(|e| unreadable(&entry.path(), &e.to_string()))?;
            if file_type.is_symlink() {
                return Err(unreadable(&entry.path(), "a link, not a real folder"));
            }
            // Lock files and other loose files are not runs.
            if file_type.is_dir() {
                names.push(entry.file_name());
            }
        }
        names.sort();
        for name in names {
            folders.push((
                format!("{root}/{}", name.to_string_lossy()),
                dir.join(&name),
            ));
        }
    }
    Ok(folders)
}

/// The bytes of one file of a run folder. `None` when it is missing. Anything but a regular
/// file refuses, so a link or a FIFO is never read.
fn read_run_file(file: &Path) -> Result<Option<Vec<u8>>, Refusal> {
    match std::fs::symlink_metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(file, &e.to_string())),
        Ok(meta) if !meta.is_file() => return Err(unreadable(file, "not a regular file")),
        Ok(_) => {}
    }
    std::fs::read(file)
        .map(Some)
        .map_err(|e| unreadable(file, &e.to_string()))
}

/// Reads the spend file of each run folder. A missing root or spend file adds nothing. A
/// link refuses: `stats` reads only real folders and files under the adlc-next folder.
pub fn read_spends(common_dir: &Path) -> Result<Vec<RunSpend>, Refusal> {
    let mut spends = Vec::new();
    for (run, dir) in run_folders(common_dir)? {
        let file = dir.join("spend.jsonl");
        let Some(bytes) = read_run_file(&file)? else {
            continue;
        };
        let text = String::from_utf8(bytes).map_err(|_| bad_line(&file, 1))?;
        spends.push(RunSpend {
            run,
            cover: Cover::of(&dir),
            file,
            text,
        });
    }
    Ok(spends)
}

/// Reads the `log.jsonl` of each run folder with its run label, as `status` reads it: a
/// line that is not a JSON object counts as no line. A missing log adds nothing. A link or a
/// log that cannot be read refuses `stats-unreadable` and names the path.
pub fn read_run_logs(common_dir: &Path) -> Result<Vec<(String, Vec<Value>)>, Refusal> {
    let mut logs = Vec::new();
    for (run, dir) in run_folders(common_dir)? {
        let file = dir.join("log.jsonl");
        let Some(bytes) = read_run_file(&file)? else {
            continue;
        };
        logs.push((run, log_entries(&String::from_utf8_lossy(&bytes))));
    }
    Ok(logs)
}

/// Reads the `log.jsonl` of each run folder, as `status` reads it: a line that is not a JSON
/// object counts as no line. A missing log adds nothing. A link or a log that cannot be read
/// refuses `stats-unreadable` and names the path.
pub fn read_logs(common_dir: &Path) -> Result<Vec<Vec<Value>>, Refusal> {
    Ok(read_run_logs(common_dir)?
        .into_iter()
        .map(|(_, entries)| entries)
        .collect())
}

/// Reads the `mutation/telemetry.jsonl` of each run folder that has one, as `stats` reads a
/// log: a line that is not a JSON object counts as no line, and a missing file adds nothing.
pub fn read_telemetry(common_dir: &Path) -> Result<Vec<Vec<Value>>, Refusal> {
    let mut telemetry = Vec::new();
    for (_, dir) in run_folders(common_dir)? {
        let file = dir.join("mutation").join("telemetry.jsonl");
        let Some(bytes) = read_run_file(&file)? else {
            continue;
        };
        telemetry.push(log_entries(&String::from_utf8_lossy(&bytes)));
    }
    Ok(telemetry)
}

/// The classic-path counts of one run's telemetry file. A missing or unreadable file counts as
/// no telemetry.
pub(crate) fn classic_path_in(dir: &Path) -> Value {
    match std::fs::read_to_string(dir.join("mutation").join("telemetry.jsonl")) {
        Ok(text) => classic_path(&[log_entries(&text)]),
        Err(_) => classic_path(&[]),
    }
}

/// Sums the classic-path counts over all runs, using only the last valid telemetry line of
/// each run because each line holds the cumulative outcomes of its call. Each line's decided
/// outcomes (all outcomes except `pending`) count as mutants; each `classicReasons` count sums
/// the mutants that used the classic path and its reason. A missing field adds nothing.
pub fn classic_path(telemetry: &[Vec<Value>]) -> Value {
    let mut mutants = 0u64;
    let mut classic = 0u64;
    let mut reasons = BTreeMap::<String, u64>::new();
    for entries in telemetry {
        let Some(line) = entries.last() else {
            continue;
        };
        if let Some(outcomes) = line["outcomes"].as_object() {
            for (outcome, count) in outcomes {
                if outcome != "pending" {
                    mutants = mutants.saturating_add(count.as_u64().unwrap_or(0));
                }
            }
        }
        if let Some(counts) = line["classicReasons"].as_object() {
            for (reason, count) in counts {
                let count = count.as_u64().unwrap_or(0);
                if count > 0 {
                    classic = classic.saturating_add(count);
                    let sum = reasons.entry(reason.clone()).or_default();
                    *sum = sum.saturating_add(count);
                }
            }
        }
    }
    json!({"mutants": mutants, "classic": classic, "reasons": reasons})
}

/// The text line of a classic-path count. It says that there is no telemetry when the count
/// is empty.
pub(crate) fn classic_path_text(path: &Value) -> String {
    let mutants = path["mutants"].as_u64().unwrap_or(0);
    let classic = path["classic"].as_u64().unwrap_or(0);
    let reasons: Vec<(String, u64)> = path["reasons"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(reason, count)| {
            let count = count.as_u64().unwrap_or(0);
            (count > 0).then_some((reason.clone(), count))
        })
        .collect();
    if mutants == 0 && classic == 0 && reasons.is_empty() {
        return "classic path: no mutation telemetry".to_owned();
    }
    let mut line = format!("classic path: {classic} of {mutants} mutants used the classic path");
    if !reasons.is_empty() {
        let list = reasons
            .iter()
            .map(|(reason, count)| format!("{reason}: {count}"))
            .collect::<Vec<_>>()
            .join(", ");
        line.push_str(&format!(" ({list})"));
    }
    line
}

/// Appends the classic-path line.
fn render_classic_path(path: &Value, out: &mut String) {
    out.push_str(&classic_path_text(path));
    out.push('\n');
}

/// The `log.jsonl` of each run folder, newest change first, read one at a time as the caller
/// asks for it. Best effort: a root or a log that cannot be read, or a link, adds nothing. A
/// caller that needs only the latest runs then reads only those.
pub(crate) fn newest_logs(common_dir: &Path) -> impl Iterator<Item = Vec<Value>> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = run_folders(common_dir)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, dir)| {
            let file = dir.join("log.jsonl");
            let meta = std::fs::symlink_metadata(&file).ok()?;
            (meta.is_file()).then_some((meta.modified().ok()?, file))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    files.into_iter().filter_map(|(_, file)| {
        let bytes = read_run_file(&file).ok()??;
        Some(log_entries(&String::from_utf8_lossy(&bytes)))
    })
}

/// The entries of a log's text. A line that is not a JSON object counts as no line.
pub fn log_entries(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(Value::is_object)
        .collect()
}

/// Time and repeats of one step across runs.
#[derive(Debug, Clone, PartialEq)]
pub struct StepRow {
    pub step: String,
    /// Runs with at least one visit of the step.
    pub runs: u64,
    /// All visits of the step.
    pub visits: u64,
    /// The median and the 90th percentile of the step's total wall time per run, over the
    /// runs where it is known. `None` without such a run.
    pub wall_p50_ms: Option<u64>,
    pub wall_p90_ms: Option<u64>,
    /// Runs of the step whose wall time is not known: a visit is open, or an anchor has no `ts`.
    pub wall_unknown: u64,
    /// The sum of the known core time, without the machine-lock wait.
    pub core_ms: u64,
    /// False when a line of the step has no `ms`.
    pub core_complete: bool,
    /// The build and test time of the step's test and baseline commands.
    pub build_ms: u64,
    pub test_ms: u64,
    /// Refused calls while the step was open.
    pub refused: u64,
    /// The refusal causes, with their counts.
    pub causes: BTreeMap<String, u64>,
    /// Refusals whose line names no cause.
    pub causes_unknown: u64,
}

impl StepRow {
    fn to_json(&self) -> Value {
        json!({
            "step": self.step,
            "runs": self.runs,
            "visits": self.visits,
            "wallP50Ms": self.wall_p50_ms,
            "wallP90Ms": self.wall_p90_ms,
            "wallUnknown": self.wall_unknown,
            "coreMs": self.core_ms,
            "coreComplete": self.core_complete,
            "buildMs": self.build_ms,
            "testMs": self.test_ms,
            "refused": self.refused,
            "causes": self.causes,
            "causesUnknown": self.causes_unknown,
        })
    }
}

/// The time from `start` to finish of the runs.
#[derive(Debug, Clone, PartialEq)]
pub struct RunTime {
    /// Runs with a log.
    pub runs: u64,
    /// Runs whose log shows them finished.
    pub finished: u64,
    /// Runs whose log shows them stopped.
    pub stopped: u64,
    /// Runs that have neither finished nor stopped.
    pub open: u64,
    /// The median and the 90th percentile over the finished runs with a known time.
    pub p50_ms: Option<u64>,
    pub p90_ms: Option<u64>,
    /// Finished runs whose open windows have an anchor without `ts`.
    pub unknown: u64,
    /// The sum of the known core time of the `start` requests that opened each run's first
    /// step, without the machine-lock wait. No step counts this time.
    pub start_core_ms: u64,
    /// False when such a `start` line has no `ms`.
    pub start_core_complete: bool,
}

impl RunTime {
    fn to_json(&self) -> Value {
        json!({
            "runs": self.runs,
            "finished": self.finished,
            "stopped": self.stopped,
            "open": self.open,
            "p50Ms": self.p50_ms,
            "p90Ms": self.p90_ms,
            "unknown": self.unknown,
            "startCoreMs": self.start_core_ms,
            "startCoreComplete": self.start_core_complete,
        })
    }
}

/// The value at percentile `p` of sorted values, by nearest rank. `None` without values.
pub(crate) fn percentile(sorted: &[u64], p: u64) -> Option<u64> {
    let rank = (sorted.len() as u64 * p).div_ceil(100).max(1);
    sorted.get(usize::try_from(rank).ok()? - 1).copied()
}

/// The step table and the run line of the logs: one row per step id, in the order of the
/// built-in step table, then other ids sorted by id.
pub fn step_times(logs: &[Vec<Value>]) -> (Vec<StepRow>, RunTime) {
    let mut walls: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut rows: BTreeMap<String, StepRow> = BTreeMap::new();
    let mut run_times = Vec::new();
    let mut run_time = RunTime {
        runs: logs.len() as u64,
        finished: 0,
        stopped: 0,
        open: 0,
        p50_ms: None,
        p90_ms: None,
        unknown: 0,
        start_core_ms: 0,
        start_core_complete: true,
    };
    for entries in logs {
        let run = crate::timing::visits(entries);
        run_time.start_core_ms = run_time.start_core_ms.saturating_add(run.start_core_ms);
        run_time.start_core_complete &= run.start_core_complete;
        match (run.state, run.run_ms) {
            (crate::timing::RunState::Finished, Some(ms)) => {
                run_time.finished += 1;
                run_times.push(ms);
            }
            (crate::timing::RunState::Finished, None) => {
                run_time.finished += 1;
                run_time.unknown += 1;
            }
            (crate::timing::RunState::Stopped, _) => run_time.stopped += 1,
            (crate::timing::RunState::Open, _) => run_time.open += 1,
        }
        for (step, visits) in run.steps {
            let row = rows.entry(step.clone()).or_insert_with(|| StepRow {
                step: step.clone(),
                runs: 0,
                visits: 0,
                wall_p50_ms: None,
                wall_p90_ms: None,
                wall_unknown: 0,
                core_ms: 0,
                core_complete: true,
                build_ms: 0,
                test_ms: 0,
                refused: 0,
                causes: BTreeMap::new(),
                causes_unknown: 0,
            });
            row.runs += 1;
            row.visits = row.visits.saturating_add(visits.visits);
            match visits.wall_ms {
                Some(ms) => walls.entry(step).or_default().push(ms),
                None => row.wall_unknown += 1,
            }
            row.core_ms = row.core_ms.saturating_add(visits.core_ms);
            row.core_complete &= visits.core_complete;
            row.build_ms = row.build_ms.saturating_add(visits.build_ms);
            row.test_ms = row.test_ms.saturating_add(visits.test_ms);
            row.refused = row.refused.saturating_add(visits.refused);
            for (cause, count) in visits.causes {
                let sum = row.causes.entry(cause).or_default();
                *sum = sum.saturating_add(count);
            }
            row.causes_unknown = row.causes_unknown.saturating_add(visits.uncaused);
        }
    }
    for (step, mut values) in walls {
        values.sort_unstable();
        if let Some(row) = rows.get_mut(&step) {
            row.wall_p50_ms = percentile(&values, 50);
            row.wall_p90_ms = percentile(&values, 90);
        }
    }
    run_times.sort_unstable();
    run_time.p50_ms = percentile(&run_times, 50);
    run_time.p90_ms = percentile(&run_times, 90);
    let order = crate::steps::builtin().ids();
    let mut rows: Vec<StepRow> = rows.into_values().collect();
    rows.sort_by(|a, b| {
        let rank = |id: &str| order.iter().position(|o| *o == id).unwrap_or(order.len());
        rank(&a.step)
            .cmp(&rank(&b.step))
            .then_with(|| a.step.cmp(&b.step))
    });
    (rows, run_time)
}

/// The fewest `light` runs with a review before `stats` proposes a tighter or looser rule.
pub const PROPOSAL_RUNS: u64 = 20;

/// How often review raises a `light` run (§7.1, "Review raises").
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewRaises {
    /// Runs whose log has a `review-level` line from `light`, or whose newest record has a
    /// `reviewLevel` from `light`: a check of `review` or `second-opinion` passed while the
    /// run was `light`.
    pub light_runs: u64,
    /// Those runs with a line or a `reviewLevel` whose `raised` is true: a confirmed review tag raised the level.
    pub raised: u64,
}

impl ReviewRaises {
    /// `tighter` when review raised at least 1 in 5 of the `light` runs, `looser` when it raised
    /// none, and `None` between the two or with fewer than [`PROPOSAL_RUNS`] runs.
    pub fn proposal(&self) -> Option<&'static str> {
        if self.light_runs < PROPOSAL_RUNS {
            None
        } else if self.raised.saturating_mul(5) >= self.light_runs {
            Some("tighter")
        } else if self.raised == 0 {
            Some("looser")
        } else {
            None
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({
            "lightRuns": self.light_runs,
            "raised": self.raised,
            "proposal": self.proposal(),
        })
    }
}

/// Counts the `light` runs that passed a review check, and those that review raised. Each run
/// counts once. A line without `from: "light"` or a boolean `raised` counts as no line.
pub fn review_raises(logs: &[Vec<Value>]) -> ReviewRaises {
    let mut out = ReviewRaises {
        light_runs: 0,
        raised: 0,
    };
    for entries in logs {
        let lines: Vec<bool> = entries
            .iter()
            .filter(|entry| entry["event"] == "review-level" && entry["from"] == "light")
            .filter_map(|entry| entry["raised"].as_bool())
            .collect();
        if !lines.is_empty() {
            out.light_runs += 1;
            if lines.contains(&true) {
                out.raised += 1;
            }
        }
    }
    out
}

/// The owner messages that the run logs record, and how many of them ADLC filled only in
/// part.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OwnerMessages {
    pub total: u64,
    pub partial: u64,
}

/// Counts the `owner-message` log events across the runs.
pub fn owner_messages(logs: &[Vec<Value>]) -> OwnerMessages {
    let mut out = OwnerMessages::default();
    for entries in logs {
        for entry in entries {
            if entry["event"] == "owner-message" {
                out.total += 1;
                if entry["structure"] != "full" {
                    out.partial += 1;
                }
            }
        }
    }
    out
}

/// A command that ran more than once on the same tree in one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeat {
    pub run: String,
    pub kind: String,
    pub key: String,
    pub tree: String,
    pub count: u64,
    /// The step ids where the command ran, in order of first appearance.
    pub steps: Vec<String>,
}

impl Repeat {
    pub fn to_json(&self) -> Value {
        json!({
            "run": self.run,
            "kind": self.kind,
            "key": self.key,
            "tree": self.tree,
            "count": self.count,
            "steps": self.steps,
        })
    }
}

/// The command kinds that `stats` checks for repeats on one tree.
const REPEAT_KINDS: [&str; 4] = ["static", "check", "syntax", "test"];

/// The repeated commands of each run: commands of one of [`REPEAT_KINDS`] with the same key
/// that ran more than once on the same tree, with contract-required reruns left out.
pub fn repeats(logs: &[(String, Vec<Value>)]) -> Vec<Repeat> {
    logs.iter()
        .flat_map(|(run, entries)| repeats_in(run, entries))
        .collect()
}

/// The repeated commands in one run's log entries.
pub fn repeats_in(run: &str, entries: &[Value]) -> Vec<Repeat> {
    let mut groups: Vec<Repeat> = Vec::new();
    for entry in entries {
        let Some(commands) = entry["commands"].as_array() else {
            continue;
        };
        for command in commands {
            if command["rerun"] == true {
                continue;
            }
            let Some(kind) = command["kind"]
                .as_str()
                .filter(|kind| REPEAT_KINDS.contains(kind))
            else {
                continue;
            };
            let Some(tree) = command["tree"].as_str().filter(|tree| !tree.is_empty()) else {
                continue;
            };
            let Some(key) = command["key"].as_str().filter(|key| !key.is_empty()) else {
                continue;
            };
            if command.get("exit").is_none_or(Value::is_null) {
                continue;
            }
            let step = command["step"]
                .as_str()
                .or_else(|| entry["reply"]["step"].as_str())
                .unwrap_or_default();
            if let Some(group) = groups
                .iter_mut()
                .find(|group| group.kind == kind && group.key == key && group.tree == tree)
            {
                group.count = group.count.saturating_add(1);
                if !step.is_empty() && !group.steps.iter().any(|known| known == step) {
                    group.steps.push(step.to_owned());
                }
            } else {
                groups.push(Repeat {
                    run: run.to_owned(),
                    kind: kind.to_owned(),
                    key: key.to_owned(),
                    tree: tree.to_owned(),
                    count: 1,
                    steps: if step.is_empty() {
                        Vec::new()
                    } else {
                        vec![step.to_owned()]
                    },
                });
            }
        }
    }
    groups.into_iter().filter(|group| group.count > 1).collect()
}

/// The `stats` reply: one row per check, one row per step, the run line, the number of run
/// folders read, and the counts of `learn report`.
pub fn stats(cwd: &Path) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let spends = read_spends(&repo.common_dir)?;
    let rows = tally(&spends)?;
    let named_logs = read_run_logs(&repo.common_dir)?;
    let logs: Vec<Vec<Value>> = named_logs
        .iter()
        .map(|(_, entries)| entries.clone())
        .collect();
    let (steps, run_time) = step_times(&logs);
    let owner = owner_messages(&logs);
    let repeats = repeats(&named_logs);
    let telemetry = read_telemetry(&repo.common_dir)?;
    Ok(json!({
        "ok": true,
        "runsRead": spends.len(),
        "checks": rows.iter().map(Row::to_json).collect::<Vec<_>>(),
        "steps": steps.iter().map(StepRow::to_json).collect::<Vec<_>>(),
        "runTime": run_time.to_json(),
        "repeats": repeats.iter().map(Repeat::to_json).collect::<Vec<_>>(),
        "reviewRaises": review_raises(&logs).to_json(),
        "ownerMessages": {"total": owner.total, "partial": owner.partial},
        "classicPath": classic_path(&telemetry),
        "findings": crate::learn::learned::stats_findings(&repo.top),
    }))
}

/// The text form of a `stats` reply.
pub fn render(reply: &Value) -> String {
    let mut out = String::new();
    let rows = reply["checks"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        out.push_str("no check has run\n");
    } else {
        let mut table = vec![[
            "check".to_string(),
            "runs".into(),
            "calls".into(),
            "cost_usd".into(),
            "items".into(),
            "acted_on".into(),
        ]];
        let mut partial = false;
        let mut unrecorded = 0;
        let mut no_record = false;
        for row in &rows {
            let complete = row["costComplete"] == true;
            partial |= !complete;
            unrecorded += row["unrecorded"].as_u64().unwrap_or(0);
            no_record |= row["check"] != COVERED_CHECK;
            table.push([
                row["check"].as_str().unwrap_or_default().to_string(),
                row["runs"].to_string(),
                row["calls"].to_string(),
                crate::lower_bound::mark(
                    format!("{:.4}", row["costUsd"].as_f64().unwrap_or_default()),
                    complete,
                ),
                row["items"].to_string(),
                row["actedOn"]
                    .as_u64()
                    .map_or_else(|| "-".to_string(), |n| n.to_string()),
            ]);
        }
        let widths: Vec<usize> = (0..6)
            .map(|col| table.iter().map(|row| row[col].len()).max().unwrap_or(0))
            .collect();
        for row in &table {
            let mut line = format!("{:<w$}", row[0], w = widths[0]);
            for col in 1..6 {
                line.push_str(&format!("  {:>w$}", row[col], w = widths[col]));
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        if partial {
            out.push_str("+ Some calls have no known cost. The cost is a lower bound.\n");
        }
        if unrecorded > 0 {
            out.push_str(&format!(
                "acted_on: - for {COVERED_CHECK}: {unrecorded} runs have items without a valid cover record. The core keeps the record at build.\n"
            ));
        }
        if no_record {
            out.push_str(&format!(
                "acted_on: - for a check other than {COVERED_CHECK} means no evidence records it.\n"
            ));
        }
    }
    render_steps(reply, &mut out);
    render_repeats(&reply["repeats"], &mut out);
    render_review_raises(&reply["reviewRaises"], &mut out);
    if let Some(owner) = reply.get("ownerMessages") {
        out.push_str(&format!(
            "owner messages: {}, {} partial\n",
            owner["total"].as_u64().unwrap_or(0),
            owner["partial"].as_u64().unwrap_or(0)
        ));
    }
    render_classic_path(&reply["classicPath"], &mut out);
    let findings = &reply["findings"];
    if let Some(code) = findings["unavailable"].as_str() {
        out.push_str(&format!(
            "recurring findings: not available ({code}). Run adlc-next learn report for the reason.\n"
        ));
    } else {
        out.push_str(&format!(
            "recurring findings: {} clusters, {} below the threshold, {} noisy, in {} merged certified runs (adlc-next learn report)\n",
            findings["clusters"], findings["belowThreshold"], findings["noisy"], findings["runs"]["scanned"]
        ));
        out.push_str(&format!(
            "without a learning: {} clusters (adlc-next learn propose)\n",
            findings["unlearned"]
        ));
        let recurrence = &findings["recurrence"];
        out.push_str(&format!(
            "recurrence: {} per 10 runs ({} of {} runs hit a recurring cluster)\n",
            rate(&recurrence["per10"]),
            recurrence["recurringRuns"],
            recurrence["runs"]
        ));
        for learning in findings["learnings"].as_array().into_iter().flatten() {
            let target = match learning["targetMet"].as_bool() {
                Some(true) => "target met".to_string(),
                Some(false) => "target not met".to_string(),
                None => format!(
                    "target judged after {} runs",
                    crate::learn::learned::TARGET_RUNS
                ),
            };
            out.push_str(&format!(
                "  {}: {} per 10 runs before, {} after in {} runs, {target}\n",
                learning["id"].as_str().unwrap_or_default(),
                rate(&learning["before"]),
                rate(&learning["after"]),
                learning["afterRuns"]
            ));
        }
    }
    out
}

/// The most frequent refusal causes that a row of the step table shows.
const TOP_CAUSES: usize = 3;

/// Appends the step table and the run line.
fn render_steps(reply: &Value, out: &mut String) {
    let rows = reply["steps"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        out.push_str("no step has run\n");
    } else {
        let mut table = vec![[
            "step".to_string(),
            "runs".into(),
            "visits".into(),
            "wall_p50".into(),
            "wall_p90".into(),
            "core".into(),
            "build".into(),
            "test".into(),
            "refused".into(),
            "top causes".into(),
        ]];
        let mut wall_unknown = 0;
        let mut core_partial = false;
        for row in &rows {
            wall_unknown += row["wallUnknown"].as_u64().unwrap_or(0);
            let complete = row["coreComplete"] == true;
            core_partial |= !complete;
            let mut causes: Vec<(String, u64)> = row["causes"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(cause, n)| (cause.clone(), n.as_u64().unwrap_or(0)))
                .collect();
            if let Some(n) = row["causesUnknown"].as_u64().filter(|n| *n > 0) {
                causes.push(("unknown".into(), n));
            }
            causes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let top: Vec<String> = causes
                .iter()
                .take(TOP_CAUSES)
                .map(|(cause, n)| format!("{cause} {n}"))
                .collect();
            table.push([
                row["step"].as_str().unwrap_or_default().to_string(),
                row["runs"].to_string(),
                row["visits"].to_string(),
                duration(&row["wallP50Ms"]),
                duration(&row["wallP90Ms"]),
                format!(
                    "{}{}",
                    duration(&row["coreMs"]),
                    if complete { "" } else { "+" }
                ),
                duration(&row["buildMs"]),
                duration(&row["testMs"]),
                row["refused"].to_string(),
                top.join(", "),
            ]);
        }
        let widths: Vec<usize> = (0..10)
            .map(|col| table.iter().map(|row| row[col].len()).max().unwrap_or(0))
            .collect();
        for row in &table {
            let mut line = format!("{:<w$}", row[0], w = widths[0]);
            for col in 1..9 {
                line.push_str(&format!("  {:>w$}", row[col], w = widths[col]));
            }
            line.push_str(&format!("  {}", row[9]));
            out.push_str(line.trim_end());
            out.push('\n');
        }
        if wall_unknown > 0 {
            out.push_str(&format!(
                "wall: {wall_unknown} step runs have an open visit or a line without a time, and count in no percentile.\n"
            ));
        }
        if core_partial {
            out.push_str("+ Some lines have no core time. The core time is a lower bound.\n");
        }
    }
    let run_time = &reply["runTime"];
    let mut line = format!(
        "runs: {} of {} finished, {} stopped, {} open",
        run_time["finished"], run_time["runs"], run_time["stopped"], run_time["open"]
    );
    if run_time["p50Ms"].is_u64() {
        line.push_str(&format!(
            ", run time median {}, p90 {}",
            duration(&run_time["p50Ms"]),
            duration(&run_time["p90Ms"])
        ));
    }
    if let Some(n) = run_time["unknown"].as_u64().filter(|n| *n > 0) {
        line.push_str(&format!(" ({n} without a known time)"));
    }
    if run_time["runs"].as_u64().unwrap_or(0) > 0 {
        line.push_str(&format!(
            ", start core {}{}",
            duration(&run_time["startCoreMs"]),
            if run_time["startCoreComplete"] == true {
                ""
            } else {
                "+"
            }
        ));
    }
    out.push_str(&line);
    out.push('\n');
}

/// Appends the repeated commands on one tree, or `none`.
fn render_repeats(repeats: &Value, out: &mut String) {
    let rows = repeats.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        out.push_str("repeats: none\n");
        return;
    }
    for row in rows {
        let steps: Vec<&str> = row["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        out.push_str(&format!(
            "repeats: {} {} on tree {} ran {} times in run {} (steps: {})\n",
            row["kind"].as_str().unwrap_or_default(),
            row["key"].as_str().unwrap_or_default(),
            row["tree"].as_str().unwrap_or_default(),
            row["count"].as_u64().unwrap_or(0),
            row["run"].as_str().unwrap_or_default(),
            steps.join(", "),
        ));
    }
}

/// Appends the review raise line, and the proposal when there is one.
pub(crate) fn render_review_raises(raises: &Value, out: &mut String) {
    let runs = raises["lightRuns"].as_u64().unwrap_or(0);
    let raised = raises["raised"].as_u64().unwrap_or(0);
    if runs == 0 {
        out.push_str("review raises: no light run has passed review\n");
        return;
    }
    out.push_str(&format!(
        "review raises: {raised} of {runs} light runs ({}%)\n",
        raised * 100 / runs
    ));
    match raises["proposal"].as_str() {
        Some("tighter") => out.push_str(
            "proposal: review raises 1 in 5 light runs or more. Consider a tighter rule: a lower light line limit, or a level floor for the paths that review raised.\n",
        ),
        Some("looser") => out.push_str(&format!(
            "proposal: review raised no light run in {runs} runs. The light rules may be tighter than this repository needs.\n"
        )),
        _ => {}
    }
}

/// A length of time in milliseconds, such as `850ms`, `12s`, `4m05s` or `2h03m`. `-` when
/// it is not known.
fn duration(ms: &Value) -> String {
    let Some(ms) = ms.as_u64() else {
        return "-".to_string();
    };
    let seconds = ms / 1000;
    match seconds {
        0 => format!("{ms}ms"),
        1..60 => format!("{seconds}s"),
        60..3600 => format!("{}m{:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h{:02}m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// A rate per 10 runs, or `-` without runs.
fn rate(value: &Value) -> String {
    value
        .as_f64()
        .map_or_else(|| "-".to_string(), |rate| format!("{rate:.2}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spend(run: &str, lines: &[&str]) -> RunSpend {
        RunSpend {
            cover: Cover::Covered(0),
            run: run.into(),
            file: PathBuf::from(format!("{run}/spend.jsonl")),
            text: lines.iter().map(|line| format!("{line}\n")).collect(),
        }
    }

    const PLAIN: &str = r#"{"step":"signals","role":"judge","model":"m","family":"f","tokens_in":1,"tokens_out":2,"cost_usd":0.5}"#;

    #[test]
    fn plain_lines_make_no_row() {
        assert_eq!(tally(&[spend("runs/a", &[PLAIN])]).unwrap(), vec![]);
    }

    #[test]
    fn check_ids_are_plain_words() {
        assert!(check_id_ok("premortem"));
        assert!(!check_id_ok(""));
        assert!(!check_id_ok("Premortem"));
        assert!(!check_id_ok("pre\u{1b}[31m"));
        assert!(!check_id_ok(&"a".repeat(MAX_CHECK_ID + 1)));
    }

    #[test]
    fn render_prints_dashes_for_acted_on() {
        let reply = json!({"checks":[{"check":"premortem","runs":1,"calls":2,"costUsd":0.25,
            "costComplete":false,"items":3,"unusable":0,"actedOn":null}],
            "findings":{"unavailable":"learn-no-base"}});
        let text = render(&reply);
        assert!(
            text.contains("premortem     1      2   0.2500+      3         -"),
            "{text}"
        );
        assert!(text.contains("lower bound"), "{text}");
        assert!(text.contains("learn-no-base"), "{text}");
        assert!(text.contains("repeats: none\n"), "{text}");
        assert!(
            text.contains("classic path: no mutation telemetry\n"),
            "{text}"
        );
        let reply = json!({
            "checks": [],
            "steps": [],
            "repeats": [{"run":"runs/T-1","kind":"test","key":"abc","tree":"tree-a",
                "count":2,"steps":["build","static-checks"]}],
            "runTime": {"runs":0,"finished":0,"stopped":0,"open":0},
            "reviewRaises": {"lightRuns": 0, "raised": 0, "proposal": null},
            "classicPath": {"mutants": 10, "classic": 3,
                "reasons": {"no-switch-form": 2, "verdict-undecided": 1}},
            "findings": {"unavailable":"learn-no-base"},
        });
        let text = render(&reply);
        assert!(
            text.contains(
                "repeats: test abc on tree tree-a ran 2 times in run runs/T-1 (steps: build, static-checks)\n"
            ),
            "{text}"
        );
        let classic = text.find("classic path: 3 of 10 mutants used the classic path (no-switch-form: 2, verdict-undecided: 1)\n").unwrap_or_else(|| panic!("{text}"));
        assert!(text.find("review raises:").unwrap() < classic, "{text}");
        assert!(
            classic < text.find("recurring findings:").unwrap(),
            "{text}"
        );
    }

    #[test]
    fn render_prints_acted_on_and_says_why_a_count_is_missing() {
        let reply = json!({"checks":[
            {"check":"premortem","runs":2,"calls":2,"costUsd":0.5,"costComplete":true,
                "items":3,"unusable":0,"actedOn":2,"unrecorded":0},
            {"check":"spec-lint","runs":1,"calls":1,"costUsd":0.0,"costComplete":true,
                "items":1,"unusable":0,"actedOn":null,"unrecorded":0}],
            "findings":{"unavailable":"learn-no-base"}});
        let text = render(&reply);
        assert!(
            text.contains("premortem     2      2    0.5000      3         2"),
            "{text}"
        );
        assert!(!text.contains("cover record"), "{text}");
        assert!(
            text.contains("other than premortem means no evidence"),
            "{text}"
        );
        let reply = json!({"checks":[
            {"check":"premortem","runs":2,"calls":2,"costUsd":0.5,"costComplete":true,
                "items":3,"unusable":0,"actedOn":null,"unrecorded":1}],
            "findings":{"unavailable":"learn-no-base"}});
        let text = render(&reply);
        assert!(
            text.contains("premortem: 1 runs have items without a valid cover record"),
            "{text}"
        );
        assert!(!text.contains("other than premortem"), "{text}");
    }

    #[test]
    fn an_unrecorded_run_fails_closed() {
        let line = r#"{"step":"premortem","role":"premortem","model":"m","family":"f","tokens_in":1,"tokens_out":1,"cost_usd":0.1,"check":"premortem","items":2}"#;
        let mut covered = spend("runs/a", &[line, line]);
        covered.cover = Cover::Covered(2);
        let rows = tally(std::slice::from_ref(&covered)).unwrap();
        assert_eq!((rows[0].acted_on, rows[0].unrecorded), (Some(2), 0));
        let mut missing = spend("runs/b", &[line]);
        missing.cover = Cover::Unrecorded;
        let rows = tally(&[covered, missing]).unwrap();
        assert_eq!((rows[0].acted_on, rows[0].unrecorded), (None, 1));
    }
}
