//! Append-only usage evidence, summed per run and per step.

use crate::{Resolution, Usage};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, BufRead, Write};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct Totals {
    pub calls: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: f64,
    pub cost_complete: bool,
}

impl Default for Totals {
    fn default() -> Self {
        Self {
            calls: 0,
            tokens_in: 0,
            tokens_out: 0,
            cost_usd: 0.0,
            cost_complete: true,
        }
    }
}

impl Totals {
    fn add(&mut self, usage: &Usage) -> io::Result<()> {
        self.calls = self.calls.checked_add(1).ok_or_else(invalid)?;
        self.tokens_in = self
            .tokens_in
            .checked_add(usage.tokens_in)
            .ok_or_else(invalid)?;
        self.tokens_out = self
            .tokens_out
            .checked_add(usage.tokens_out)
            .ok_or_else(invalid)?;
        match usage.cost_usd {
            Some(cost) => self.cost_usd += cost,
            None => self.cost_complete = false,
        }
        if !self.cost_usd.is_finite() {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct SpendSummary {
    pub run: Totals,
    pub by_step: BTreeMap<String, Totals>,
}

pub fn record(path: &Path, step: &str, resolution: &Resolution, usage: &Usage) -> io::Result<()> {
    record_with(path, step, resolution, usage, &|value| value.clone())
}

pub(crate) fn record_with(
    path: &Path,
    step: &str,
    resolution: &Resolution,
    usage: &Usage,
    scrub: &dyn Fn(&Value) -> Value,
) -> io::Result<()> {
    record_with_model(
        path,
        step,
        resolution,
        usage,
        scrub,
        resolution.model.as_str(),
        None,
    )
}

pub(crate) fn record_with_model(
    path: &Path,
    step: &str,
    resolution: &Resolution,
    usage: &Usage,
    scrub: &dyn Fn(&Value) -> Value,
    model: &str,
    check: Option<(&str, Option<u64>)>,
) -> io::Result<()> {
    if usage
        .cost_usd
        .is_some_and(|cost| !cost.is_finite() || cost < 0.0)
    {
        return Err(invalid());
    }
    let mut entry = json!({"step":step,"role":resolution.role.as_str(),"model":model,"family":resolution.family,"tokens_in":usage.tokens_in,"tokens_out":usage.tokens_out,"cost_usd":usage.cost_usd});
    // A judgment check adds exactly two fields: its id and how many items it raised.
    if let Some((id, items)) = check {
        entry["check"] = json!(id);
        entry["items"] = json!(items);
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let entry = scrub(&entry);
    let line = format!("{entry}\n");
    file.write_all(line.as_bytes())?;
    file.sync_all()
}

/// The usage of one spend line, or an error for a line that is not valid spend evidence.
fn usage_of(entry: &Value) -> io::Result<Usage> {
    let cost_usd = match entry.get("cost_usd") {
        Some(Value::Null) => None,
        Some(v) => Some(
            v.as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or_else(invalid)?,
        ),
        None => return Err(invalid()),
    };
    Ok(Usage {
        tokens_in: entry["tokens_in"].as_u64().ok_or_else(invalid)?,
        tokens_out: entry["tokens_out"].as_u64().ok_or_else(invalid)?,
        cost_usd,
    })
}

/// Calls the closure for each valid spend line. A missing file has no line.
fn each_line(
    path: &Path,
    mut f: impl FnMut(&Value, &str, &Usage) -> io::Result<()>,
) -> io::Result<()> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for line in io::BufReader::new(file).lines() {
        let entry: Value = serde_json::from_str(&line?).map_err(|_| invalid())?;
        let step = entry["step"].as_str().ok_or_else(invalid)?;
        let usage = usage_of(&entry)?;
        f(&entry, step, &usage)?;
    }
    Ok(())
}

/// The totals of the run and of each step. A line whose model is `harness` counts nowhere, as in
/// [`by_call`]: the core saw no model call, so its unknown cost does not make a total incomplete.
pub fn summary(path: &Path) -> io::Result<SpendSummary> {
    let mut result = SpendSummary::default();
    each_line(path, |entry, step, usage| {
        if is_harness(entry) {
            return Ok(());
        }
        result.run.add(usage)?;
        result.by_step.entry(step.into()).or_default().add(usage)
    })?;
    Ok(result)
}

/// A billed call's key in [`by_call`]: its step, role and model.
pub type CallKey = (String, String, String);

/// The totals per step, role and model. A line with no `role` or `model` counts under an empty
/// name. A line whose model is `harness` is a judgment check that a harness subagent answered:
/// the core saw no model call, so it counts nowhere.
pub fn by_call(path: &Path) -> io::Result<BTreeMap<CallKey, Totals>> {
    let mut result = BTreeMap::<CallKey, Totals>::new();
    each_line(path, |entry, step, usage| {
        if is_harness(entry) {
            return Ok(());
        }
        let model = entry["model"].as_str().unwrap_or_default();
        let role = entry["role"].as_str().unwrap_or_default();
        result
            .entry((step.into(), role.into(), model.into()))
            .or_default()
            .add(usage)
    })?;
    Ok(result)
}

/// Whether a spend line records a judgment check that a harness subagent answered.
fn is_harness(entry: &Value) -> bool {
    entry["model"].as_str() == Some("harness")
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid spend evidence. Restore spend.jsonl from a known good copy; do not treat a partial total as complete.",
    )
}
