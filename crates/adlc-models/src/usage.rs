//! Harness usage evidence. Keep it separate from direct provider spend.

use crate::spend::{SpendSummary, Totals};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub source: String,
    pub semantics: String,
    pub session: String,
    pub parent_session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UsageRecord {
    pub scope: Session,
    pub message: String,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub created: u64,
    pub completed: Option<u64>,
    pub finish: Option<String>,
    pub complete: bool,
    pub failed: bool,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub reasoning: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub cost_usd: Option<f64>,
    pub reported_cost_usd: Option<f64>,
    pub unknown: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DispatchRecord {
    pub scope: Session,
    pub call: String,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub brief_sha256: Option<String>,
    pub started_at: Option<u64>,
    /// Receipt time. When available, the first usage marks the dispatch's step instead.
    pub reported_at: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Record {
    Message(UsageRecord),
    Dispatch(DispatchRecord),
}

#[derive(Debug, Default)]
pub struct UsageLog {
    pub records: Vec<UsageRecord>,
    pub dispatches: Vec<DispatchRecord>,
}

impl UsageLog {
    pub fn from_records(entries: impl IntoIterator<Item = Record>) -> Self {
        let (mut records, mut dispatches) = (BTreeMap::new(), BTreeMap::new());
        for entry in entries {
            match entry {
                Record::Message(r) => {
                    records.insert(key(&r.scope, &r.message), r);
                }
                Record::Dispatch(r) => {
                    dispatches.insert(key(&r.scope, &r.call), r);
                }
            }
        }
        Self {
            records: records.into_values().collect(),
            dispatches: dispatches.into_values().collect(),
        }
    }
}

fn key(scope: &Session, id: &str) -> (String, String, String) {
    (scope.source.clone(), scope.session.clone(), id.into())
}

fn session(scope: &Session) -> (&str, &str) {
    (&scope.source, &scope.session)
}

impl Session {
    fn from_json(v: &Value) -> io::Result<Self> {
        Ok(Self {
            source: required_string(v, "source")?,
            semantics: required_string(v, "semantics")?,
            session: required_string(v, "session")?,
            parent_session: optional(v, "parentSession", Value::as_str)?.map(str::to_owned),
        })
    }
}

const TOKEN_KINDS: [&str; 5] = ["input", "output", "reasoning", "cacheRead", "cacheWrite"];

impl UsageRecord {
    fn parse(scope: Session, v: &Value, id: &str) -> io::Result<Self> {
        Ok(Self {
            scope,
            message: required_string(v, id)?,
            agent: optional(v, "agent", Value::as_str)?.map(str::to_owned),
            model: optional(v, "model", Value::as_str)?.map(str::to_owned),
            created: v["created"].as_u64().ok_or_else(invalid)?,
            completed: optional(v, "completed", Value::as_u64)?,
            finish: optional(v, "finish", Value::as_str)?.map(str::to_owned),
            complete: false,
            failed: false,
            input: optional(v, "input", Value::as_u64)?,
            output: optional(v, "output", Value::as_u64)?,
            reasoning: optional(v, "reasoning", Value::as_u64)?,
            cache_read: optional(v, "cacheRead", Value::as_u64)?,
            cache_write: optional(v, "cacheWrite", Value::as_u64)?,
            cost_usd: optional(v, "costUsd", cost)?,
            reported_cost_usd: None,
            unknown: BTreeMap::new(),
        })
    }

    fn tokens(&self) -> [Option<u64>; 5] {
        [
            self.input,
            self.output,
            self.reasoning,
            self.cache_read,
            self.cache_write,
        ]
    }

    fn from_message(scope: Session, v: &Value, id: &str) -> io::Result<Self> {
        let mut r = Self::parse(scope, v, id)?;
        r.failed = optional(v, "error", Value::as_bool)?.unwrap_or(false);
        r.complete = r.completed.is_some() || r.finish.is_some() || r.failed;
        let reason = if r.complete {
            "not-exposed"
        } else {
            "message-incomplete"
        };
        for (name, tokens) in TOKEN_KINDS.into_iter().zip(r.tokens()) {
            if tokens.is_none() {
                r.unknown.insert(name.into(), reason.into());
            }
        }
        if r.cost_usd == Some(0.0) && r.tokens().into_iter().flatten().any(|n| n > 0) {
            r.reported_cost_usd = r.cost_usd.take();
            r.unknown
                .insert("costUsd".into(), "zero-cost-reported".into());
        } else if r.cost_usd.is_none() {
            r.unknown.insert("costUsd".into(), reason.into());
        }
        Ok(r)
    }

    /// Convert the fields of an OpenCode V2 assistant message without reading its content.
    pub fn from_opencode_message(scope: Session, v: &Value) -> io::Result<Self> {
        let model = optional(v, "model", Value::as_object)?
            .map(|_| {
                Ok::<_, io::Error>(format!(
                    "{}/{}",
                    required_string(&v["model"], "providerID")?,
                    required_string(&v["model"], "id")?
                ))
            })
            .transpose()?;
        let time = &v["time"];
        let tokens = &v["tokens"];
        Self::from_message(
            scope,
            &json!({
                "id":v["id"], "model":model, "agent":v["agent"], "finish":v["finish"], "error":v["error"],
                "created":time["created"], "completed":time["completed"], "costUsd":v["cost"],
                "input":tokens["input"], "output":tokens["output"], "reasoning":tokens["reasoning"],
                "cacheRead":tokens["cache"]["read"], "cacheWrite":tokens["cache"]["write"],
            }),
            "id",
        )
    }

    pub fn to_json(&self) -> Value {
        let s = &self.scope;
        json!({
            "source": s.source, "semantics": s.semantics, "session": s.session, "parentSession": s.parent_session,
            "message": self.message, "model": self.model, "agent": self.agent, "created": self.created,
            "completed": self.completed, "finish": self.finish, "complete": self.complete, "failed": self.failed,
            "input": self.input, "output": self.output, "reasoning": self.reasoning, "cacheRead": self.cache_read,
            "cacheWrite": self.cache_write, "costUsd": self.cost_usd, "reportedCostUsd": self.reported_cost_usd,
            "unknown": self.unknown,
        })
    }
}

impl DispatchRecord {
    fn parse(scope: Session, v: &Value, reported_at: u64) -> io::Result<Self> {
        Ok(Self {
            scope,
            call: required_string(v, "call")?,
            agent: optional(v, "agent", Value::as_str)?.map(str::to_owned),
            model: optional(v, "model", Value::as_str)?.map(str::to_owned),
            brief_sha256: optional(v, "briefSha256", Value::as_str)?.map(str::to_owned),
            started_at: optional(v, "startedAt", Value::as_u64)?,
            reported_at,
        })
    }

    pub fn to_json(&self) -> Value {
        let s = &self.scope;
        json!({
            "source": s.source, "semantics": s.semantics, "session": s.session, "parentSession": s.parent_session,
            "call": self.call, "agent": self.agent, "model": self.model, "briefSha256": self.brief_sha256,
            "startedAt": self.started_at, "reportedAt": self.reported_at,
        })
    }
}

impl Record {
    pub fn to_json(&self) -> Value {
        match self {
            Self::Message(r) => r.to_json(),
            Self::Dispatch(r) => r.to_json(),
        }
    }

    pub fn from_json(v: &Value) -> io::Result<Self> {
        let scope = Session::from_json(v)?;
        match (v.get("message"), v.get("call")) {
            (Some(_), None) => {
                let mut raw = v.clone();
                raw["error"] = v["failed"].clone();
                if !v["failed"].is_boolean() {
                    return Err(invalid());
                }
                let reported = optional(v, "reportedCostUsd", cost)?;
                if let Some(cost) = reported {
                    raw["costUsd"] = json!(cost);
                }
                let r = UsageRecord::from_message(scope, &raw, "message")?;
                let canonical = r.to_json();
                if canonical
                    .as_object()
                    .is_some_and(|fields| fields.keys().all(|key| v.get(key).is_some()))
                    && v["complete"].as_bool() == Some(r.complete)
                    && v["unknown"] == canonical["unknown"]
                    && optional(v, "costUsd", cost)? == r.cost_usd
                    && reported == r.reported_cost_usd
                {
                    Ok(Self::Message(r))
                } else {
                    Err(invalid())
                }
            }
            (None, Some(_)) => {
                let at = v["reportedAt"].as_u64().ok_or_else(invalid)?;
                let r = DispatchRecord::parse(scope, v, at)?;
                if !["parentSession", "agent", "model", "briefSha256"]
                    .iter()
                    .all(|key| v.get(key).is_some())
                {
                    return Err(invalid());
                }
                Ok(Self::Dispatch(r))
            }
            _ => Err(invalid()),
        }
    }
}

/// Normalize a `usage` operation. The caller supplies the receipt time in Unix milliseconds.
pub fn normalize(report: &Value, reported_at: u64) -> io::Result<Vec<Record>> {
    let scope = Session::from_json(report)?;
    let messages = report["messages"].as_array().ok_or_else(invalid)?;
    let mut records = Vec::new();
    if !report["dispatch"].is_null() {
        records.push(Record::Dispatch(DispatchRecord::parse(
            scope.clone(),
            &report["dispatch"],
            reported_at,
        )?));
    }
    for message in messages {
        records.push(Record::Message(UsageRecord::from_opencode_message(
            scope.clone(),
            message,
        )?));
    }
    Ok(records)
}

pub fn append(path: &Path, records: &[Record]) -> io::Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    for r in records {
        file.write_all(format!("{}\n", r.to_json()).as_bytes())?;
    }
    file.sync_all()
}

pub fn read(path: &Path) -> io::Result<Option<UsageLog>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let records = BufReader::new(file)
        .lines()
        .map(|line| {
            let line = line.map_err(|e| {
                if e.kind() == io::ErrorKind::InvalidData {
                    invalid()
                } else {
                    e
                }
            })?;
            Record::from_json(&serde_json::from_str(&line).map_err(|_| invalid())?)
        })
        .collect::<io::Result<Vec<_>>>()?;
    Ok(Some(UsageLog::from_records(records)))
}

fn cost(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
}

fn required_string(v: &Value, field: &str) -> io::Result<String> {
    v[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(invalid)
}

fn optional<'a, T>(
    v: &'a Value,
    field: &str,
    parse: impl FnOnce(&'a Value) -> Option<T>,
) -> io::Result<Option<T>> {
    match &v[field] {
        Value::Null => Ok(None),
        value => parse(value).map(Some).ok_or_else(invalid),
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid usage evidence. Restore usage.jsonl from a known good copy; do not treat a partial total as complete.",
    )
}

/// The same boundaries used to compute step wall time, in Unix milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct StepWindow<'a> {
    pub step: &'a str,
    pub since: u64,
    pub until: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
pub struct IssuedBrief<'a> {
    pub step: &'a str,
    pub sha256: &'a str,
    pub role: &'a str,
    pub model: &'a str,
    /// The brief's usage counts under `step` in whichever window it falls: the first window of
    /// `step` that ends after the message, else the last one. Without a window of `step`, the
    /// usage stays in the window of its time.
    pub charged: bool,
}

pub struct Attribution<'a> {
    pub holders: &'a [&'a str],
    pub started: u64,
    pub finished: Option<u64>,
    pub briefs: &'a [IssuedBrief<'a>],
}

#[derive(Default)]
struct Amount<T> {
    value: Option<T>,
    missing: bool,
}

impl<T: Copy> Amount<T> {
    fn add(&mut self, value: Option<T>, sum: impl FnOnce(T, T) -> Option<T>) {
        match (self.value, value) {
            (Some(a), Some(b)) => {
                if let Some(value) = sum(a, b) {
                    self.value = Some(value);
                } else {
                    self.missing = true;
                }
            }
            (None, Some(b)) => self.value = Some(b),
            (_, None) => self.missing = true,
        }
    }
}

#[derive(Default)]
struct Aggregate {
    tokens: [Amount<u64>; 5],
    cost: Amount<f64>,
    messages: u64,
    failed: u64,
    missing: bool,
}

impl Aggregate {
    fn add(&mut self, r: &UsageRecord) {
        self.messages += 1;
        self.failed += u64::from(r.failed);
        self.missing |= !r.complete;
        for (sum, value) in self.tokens.iter_mut().zip(r.tokens()) {
            sum.add(value, u64::checked_add);
        }
        self.cost
            .add(r.cost_usd, |a, b| (a + b).is_finite().then_some(a + b));
    }

    fn json(&self) -> Value {
        let count_known = |missing: bool| !self.missing && self.messages > 0 && !missing;
        let mut result = json!({
            "messages":self.messages, "failed":self.failed,
            "complete":count_known(self.cost.missing || self.tokens.iter().any(|amount| amount.missing)),
            "costUsd":{"value":self.cost.value,"complete":count_known(self.cost.missing)}
        });
        for (name, amount) in TOKEN_KINDS.into_iter().zip(&self.tokens) {
            result[name] = json!({"value":amount.value,"complete":count_known(amount.missing)});
        }
        result
    }
}

#[derive(Default)]
struct Context {
    peak: Option<u64>,
    over100k: u64,
    over200k: u64,
    missing: u64,
}

impl Context {
    fn add(&mut self, r: &UsageRecord) {
        let prompt = (r.complete && r.scope.semantics == "opencode-v2")
            .then(|| {
                r.input?
                    .checked_add(r.cache_read?)?
                    .checked_add(r.cache_write?)
            })
            .flatten();
        if let Some(prompt) = prompt {
            self.peak = self.peak.max(Some(prompt));
            self.over100k += u64::from(prompt > 100_000);
            self.over200k += u64::from(prompt > 200_000);
        } else {
            self.missing += 1;
        }
    }

    fn json(&self) -> Value {
        json!({"peak":self.peak,"over100k":self.over100k,"over200k":self.over200k,
            "missing":self.missing,"complete":self.peak.is_some() && self.missing == 0,
            "reason":self.peak.is_none().then_some("no-context-reported")})
    }
}

/// The output speed of a role's messages: complete, finished, not failed messages with a
/// known time and at least [`SPEED_MIN_TOKENS`] output and reasoning tokens.
#[derive(Default)]
struct Speed {
    messages: u64,
    tokens: u64,
    ms: u64,
}

/// The fewest output and reasoning tokens of a message that counts for [`Speed`]. A shorter
/// message is mostly latency, not speed.
const SPEED_MIN_TOKENS: u64 = 50;

impl Speed {
    fn add(&mut self, r: &UsageRecord) {
        if !r.complete || r.failed {
            return;
        }
        let Some(ms) = r.completed.and_then(|done| done.checked_sub(r.created)) else {
            return;
        };
        let Some(tokens) = r
            .output
            .zip(r.reasoning)
            .map(|(out, think)| out.saturating_add(think))
        else {
            return;
        };
        if tokens < SPEED_MIN_TOKENS || ms == 0 {
            return;
        }
        self.messages += 1;
        self.tokens = self.tokens.saturating_add(tokens);
        self.ms = self.ms.saturating_add(ms);
    }
}

#[derive(Default)]
struct RoleTotals {
    aggregate: Aggregate,
    speed: Speed,
    attribution: BTreeMap<&'static str, u64>,
    context: Context,
    /// The models that the role's messages name, such as `provider/id`.
    models: BTreeSet<String>,
}

impl RoleTotals {
    fn add(&mut self, record: &UsageRecord, role: AssignedRole<'_>) {
        self.aggregate.add(record);
        self.speed.add(record);
        self.context.add(record);
        if let Some(model) = &record.model {
            self.models.insert(model.clone());
        }
        *self
            .attribution
            .entry(role.by.or(role.reason).unwrap_or("holder"))
            .or_default() += 1;
    }

    fn json(&self) -> Value {
        let mut result = self.aggregate.json();
        result["context"] = self.context.json();
        result["attribution"] = json!(self.attribution);
        result["models"] = json!(self.models);
        if self.speed.messages > 0 {
            let speed = &self.speed;
            result["speed"] =
                json!({"messages": speed.messages, "tokens": speed.tokens, "ms": speed.ms});
        }
        result
    }
}

#[derive(Default)]
struct StepTotals<'a> {
    aggregate: Aggregate,
    roles: BTreeMap<&'a str, RoleTotals>,
    intervals: Vec<(u64, u64)>,
    timing_partial: bool,
    dispatches: Vec<Value>,
    wall: u64,
}

impl StepTotals<'_> {
    fn json(mut self) -> Value {
        let mut result = self.aggregate.json();
        let model = union_ms(&mut self.intervals);
        let no_messages = self.aggregate.messages == 0;
        let complete = !self.timing_partial && !no_messages;
        let other = complete.then(|| self.wall.saturating_sub(model));
        result["wallMs"] = json!(self.wall);
        result["modelMs"] = json!({
            "value":(complete || !self.intervals.is_empty()).then_some(model), "complete":complete
        });
        if no_messages {
            result["modelMs"]["reason"] = json!("no-messages-reported");
        }
        result["otherMs"] =
            json!({"value":other,"reason":(!complete).then_some("model-time-partial")});
        result["dispatches"] = json!(self.dispatches);
        result["byRole"] = roles_json(&self.roles);
        result
    }
}

fn roles_json(roles: &BTreeMap<&str, RoleTotals>) -> Value {
    roles
        .iter()
        .map(|(name, totals)| (name.to_string(), totals.json()))
        .collect()
}

fn union_ms(intervals: &mut [(u64, u64)]) -> u64 {
    intervals.sort_unstable();
    let (mut end, mut total) = (0, 0);
    for &(start, next) in intervals.iter() {
        if next > end {
            total += next - end.max(start);
            end = next;
        }
    }
    total
}

#[derive(Clone, Copy)]
struct AssignedRole<'a> {
    name: &'a str,
    by: Option<&'static str>,
    reason: Option<&'static str>,
}

impl AssignedRole<'_> {
    fn unknown(reason: &'static str) -> Self {
        Self {
            name: "unknown",
            by: None,
            reason: Some(reason),
        }
    }
}

fn same_model(issued: &str, reported: &str) -> bool {
    if issued.is_empty() {
        return false;
    }
    issued == reported
        || reported
            .split_once('#')
            .is_some_and(|(base, _)| base == issued)
}

fn unique_role<'a>(mut roles: impl Iterator<Item = &'a str>) -> Option<Result<&'a str, ()>> {
    let first = roles.next()?;
    if roles.all(|other| other == first) {
        Some(Ok(first))
    } else {
        Some(Err(()))
    }
}

fn role<'a>(
    scope: &Session,
    step: Option<&str>,
    dispatch: Option<&DispatchRecord>,
    ambiguous: bool,
    attribution: &Attribution<'a>,
) -> AssignedRole<'a> {
    if attribution.holders.contains(&scope.session.as_str()) {
        return AssignedRole {
            name: "main",
            by: None,
            reason: None,
        };
    }
    if ambiguous {
        return AssignedRole::unknown("ambiguous-dispatch");
    }
    let Some(d) = dispatch else {
        return AssignedRole::unknown("no-matching-dispatch");
    };
    let in_step = |b: &&IssuedBrief<'a>| step == Some(b.step) || b.charged;
    if let Some(sha) = d.brief_sha256.as_deref() {
        // First match by exact brief digest in the step's issued briefs, then across the whole
        // run so a message that crosses a step boundary or reopened round keeps its role.
        for scoped in [true, false] {
            let matched = attribution
                .briefs
                .iter()
                .filter(|b| (!scoped || in_step(b)) && b.sha256 == sha)
                .map(|b| b.role);
            if let Some(found) = unique_role(matched) {
                return match found {
                    Ok(name) => AssignedRole {
                        name,
                        by: Some("brief"),
                        reason: None,
                    },
                    Err(()) => AssignedRole::unknown("ambiguous-dispatch"),
                };
            }
        }
    }
    if let Some(model) = d.model.as_deref() {
        let matched = attribution
            .briefs
            .iter()
            .filter(|b| in_step(b) && same_model(b.model, model))
            .map(|b| b.role);
        if let Some(found) = unique_role(matched) {
            return match found {
                Ok(name) => AssignedRole {
                    name,
                    by: Some("model"),
                    reason: None,
                },
                Err(()) => AssignedRole::unknown("ambiguous-dispatch"),
            };
        }
    }
    AssignedRole::unknown("no-matching-dispatch")
}

fn belongs(
    scope: &Session,
    parents: &BTreeMap<(&str, &str), &str>,
    holders: &[&str],
    parent_of: &impl Fn(&str) -> Option<String>,
) -> bool {
    let mut id = scope.session.clone();
    let mut seen = BTreeSet::new();
    while seen.insert(id.clone()) && seen.len() <= 33 {
        if holders.contains(&id.as_str()) {
            return true;
        }
        let Some(parent) = parents
            .get(&(scope.source.as_str(), id.as_str()))
            .map(|s| (*s).to_owned())
            .or_else(|| parent_of(&id))
        else {
            break;
        };
        id = parent;
    }
    false
}

/// Summarize the deduplicated log without accessing the harness or writing run data.
pub fn summarize(
    log: Option<&UsageLog>,
    windows: &[StepWindow<'_>],
    attribution: &Attribution<'_>,
    now: u64,
) -> Value {
    summarize_with_parents(log, windows, attribution, now, |_| None)
}

/// Summarize with additional recorded session ancestry.
pub fn summarize_with_parents(
    log: Option<&UsageLog>,
    windows: &[StepWindow<'_>],
    attribution: &Attribution<'_>,
    now: u64,
    parent_of: impl Fn(&str) -> Option<String>,
) -> Value {
    let Some(log) = log else {
        return json!({"status":"not-recorded"});
    };
    let run_end = attribution.finished.unwrap_or(now);
    let in_run = |at| at >= attribution.started && at <= run_end;
    let end = |w: &StepWindow<'_>| w.until.unwrap_or(run_end);
    // A closed window excludes its end so a transition belongs to the next step.
    let window = |at| {
        windows
            .iter()
            .position(|w| at >= w.since && (at < end(w) || at == run_end && at == end(w)))
    };
    let mut steps: BTreeMap<&str, StepTotals> = BTreeMap::new();
    for w in windows {
        steps.entry(w.step).or_default().wall += end(w).saturating_sub(w.since);
    }
    let mut parents = BTreeMap::new();
    for scope in log
        .records
        .iter()
        .map(|r| &r.scope)
        .chain(log.dispatches.iter().map(|d| &d.scope))
    {
        if let Some(parent) = scope.parent_session.as_deref() {
            parents.insert(session(scope), parent);
        }
    }
    // The window of a dispatch whose brief is charged to a step, for a message at `at`.
    let charged = |d: &DispatchRecord, at: u64| {
        let sha = d.brief_sha256.as_deref()?;
        let brief = attribution
            .briefs
            .iter()
            .find(|b| b.charged && b.sha256 == sha)?;
        windows
            .iter()
            .position(|w| w.step == brief.step && end(w) > at)
            .or_else(|| windows.iter().rposition(|w| w.step == brief.step))
    };
    let belongs = |scope| belongs(scope, &parents, attribution.holders, &parent_of);
    let mut candidates = BTreeMap::<_, Vec<_>>::new();
    for (i, d) in log
        .dispatches
        .iter()
        .enumerate()
        .filter(|(_, d)| belongs(&d.scope))
    {
        candidates.entry(session(&d.scope)).or_default().push(i);
    }
    let mut usage: Vec<_> = log
        .dispatches
        .iter()
        .map(|_| (Aggregate::default(), None))
        .collect();
    let (mut run, mut roles, mut outside_run, mut unattributed_messages) =
        (Aggregate::default(), BTreeMap::<_, RoleTotals>::new(), 0, 0);
    for r in &log.records {
        if !belongs(&r.scope) {
            continue;
        }
        if !in_run(r.created) {
            outside_run += 1;
            continue;
        }
        let dispatch = candidates
            .get(&session(&r.scope))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let key = |&i: &usize| {
            let d = &log.dispatches[i];
            (d.started_at.unwrap_or(d.reported_at), &d.call)
        };
        let selected = dispatch
            .iter()
            .copied()
            .filter(|i| key(i).0 <= r.created)
            .max_by_key(key)
            .or_else(|| dispatch.iter().copied().min_by_key(key));
        let index = selected
            .and_then(|i| charged(&log.dispatches[i], r.created))
            .or_else(|| window(r.created));
        let step = index.map(|i| windows[i].step);
        let matched = selected.map(|i| {
            let (totals, first) = &mut usage[i];
            totals.add(r);
            *first = Some(first.map_or(r.created, |at: u64| at.min(r.created)));
            &log.dispatches[i]
        });
        let role = role(
            &r.scope,
            step,
            matched,
            selected.is_none() && dispatch.len() > 1,
            attribution,
        );
        run.add(r);
        roles.entry(role.name).or_default().add(r, role);
        if let Some(i) = index {
            let w = &windows[i];
            let s = steps.get_mut(w.step).expect("window step");
            s.aggregate.add(r);
            s.roles.entry(role.name).or_default().add(r, role);
            s.timing_partial |= !r.complete;
            if let Some(completed) = r.completed.filter(|&time| time >= r.created) {
                // A charged message outside the window adds no model time to it.
                let (from, to) = (r.created.max(w.since), completed.min(end(w)));
                if from <= to {
                    s.intervals.push((from, to));
                }
            } else {
                s.timing_partial = true;
            }
        } else {
            unattributed_messages += 1;
        }
    }
    let mut unplaced_dispatches = Vec::new();
    for (i, d) in log
        .dispatches
        .iter()
        .enumerate()
        .filter(|(_, d)| belongs(&d.scope))
    {
        let (totals, first) = &usage[i];
        let at = first.unwrap_or(d.started_at.unwrap_or(d.reported_at));
        if !in_run(at) {
            continue;
        }
        let index = charged(d, at).or_else(|| window(at));
        let role = role(
            &d.scope,
            index.map(|i| windows[i].step),
            Some(d),
            false,
            attribution,
        );
        let missing = first.is_none();
        let mut entry = d.to_json();
        entry["role"] = json!({"name":role.name,"by":role.by,"reason":role.reason});
        entry["usage"] = if missing { Value::Null } else { totals.json() };
        entry["reason"] = json!(missing.then_some("no-usage-reported"));
        if missing {
            run.missing = true;
            roles.entry(role.name).or_default().aggregate.missing = true;
        }
        if let Some(i) = index {
            let step = steps.get_mut(windows[i].step).expect("window step");
            if missing {
                step.aggregate.missing = true;
                step.timing_partial = true;
                step.roles.entry(role.name).or_default().aggregate.missing = true;
            }
            step.dispatches.push(entry);
        } else {
            unplaced_dispatches.push(entry);
        }
    }
    let by_step: BTreeMap<_, _> = steps
        .into_iter()
        .map(|(step, s)| (step, s.json()))
        .collect();
    json!({"status":"recorded","run":run.json(),"byStep":by_step,"byRole":roles_json(&roles),
        "outsideRun":outside_run,"unattributedMessages":unattributed_messages,"dispatchesWithoutStep":unplaced_dispatches})
}

pub fn combine_spend(core: &SpendSummary, harness: Value) -> Value {
    fn direct(totals: &Totals) -> Value {
        json!({"calls":totals.calls, "tokens_in":totals.tokens_in, "tokens_out":totals.tokens_out,
            "costUsd":totals.cost_usd, "complete":totals.cost_complete})
    }
    let by_step: BTreeMap<_, _> = core
        .by_step
        .iter()
        .map(|(step, totals)| (step, direct(totals)))
        .collect();
    let cost = &harness["run"]["costUsd"];
    let value = core.run.cost_usd + cost["value"].as_f64().unwrap_or_default();
    let complete =
        value.is_finite() && core.run.cost_complete && cost["complete"].as_bool() == Some(true);
    json!({"core":{"run":direct(&core.run),"byStep":by_step},"harness":harness,
        "costUsd":{"value":value.is_finite().then_some(value),"complete":complete}})
}
