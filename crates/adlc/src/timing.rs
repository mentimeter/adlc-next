//! Additive run measurements, never evidence or a reason to accept a request.
// Stable causes: run-fields-updated, plan-rules, command-refused,
// program-unavailable, test-passed, no-test-file, format-failed, static-failed, test-failed,
// test-command-timed-out,
// check-failed, spec-invalid, static-check-failed, lint-failed, code-changed,
// tests-changed, ticket-changed, budget-exhausted, baseline-failed, mutants-pending,
// mutants-survived, mutation-runaway, reviewer-not-answered, unclassified. Other refusal codes are their own causes.
use adlc_packs::trace;
use serde_json::{Map, Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    time::{Duration, Instant},
};

struct Timing {
    started: Instant,
    phases: BTreeMap<&'static str, u64>,
    step: Option<String>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Timing>> = const { RefCell::new(None) };
    static REPLY_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) fn scope<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Timing>, Option<Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.with(|active| *active.borrow_mut() = self.0.take());
            REPLY_DEADLINE.with(|slot| slot.set(self.1));
        }
    }
    // A sample that an earlier request took and did not log is not this request's.
    crate::host_load::forget();
    let deadline = REPLY_DEADLINE.with(|slot| slot.replace(None));
    let _restore = Restore(
        ACTIVE.with(|active| {
            active.replace(Some(Timing {
                started: adlc_base::clock::now(),
                phases: BTreeMap::new(),
                step: None,
            }))
        }),
        deadline,
    );
    trace::recording(f).0
}

/// Sets the instant when the adapter stops waiting for the current reply. `None` when no
/// fixed reply limit applies, such as when progress frames renew the limit.
pub(crate) fn set_reply_deadline(deadline: Option<Instant>) {
    REPLY_DEADLINE.with(|slot| slot.set(deadline));
}

/// How much of the adapter's reply limit is left, or `None` when no fixed limit applies.
pub(crate) fn reply_time_left() -> Option<Duration> {
    REPLY_DEADLINE.with(|slot| {
        slot.get()
            .map(|deadline| deadline.saturating_duration_since(adlc_base::clock::now()))
    })
}

/// Runs `f` with `deadline` as the reply deadline, then restores the previous one.
#[cfg(test)]
pub(crate) fn with_reply_deadline<T>(deadline: Option<Instant>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            REPLY_DEADLINE.with(|slot| slot.set(self.0));
        }
    }
    let previous = REPLY_DEADLINE.with(|slot| slot.replace(deadline));
    let _restore = Restore(previous);
    f()
}

pub(crate) fn step(step: Option<&str>) {
    ACTIVE.with(|active| {
        if let Some(timing) = active.borrow_mut().as_mut() {
            timing.step = step.map(str::to_owned);
        }
    });
}

/// The phase that older cores wrote while a run waited for their machine-wide lock.
/// Old logs still hold it, and it is not core time.
pub(crate) const MACHINE_WAIT: &str = "machine-wait";

pub(crate) fn phase<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
    let start = adlc_base::clock::now();
    let result = f();
    ACTIVE.with(|active| {
        if let Some(timing) = active.borrow_mut().as_mut() {
            let elapsed = millis(start);
            let total = timing.phases.entry(name).or_default();
            *total = total.saturating_add(elapsed);
        }
    });
    result
}

fn millis(start: Instant) -> u64 {
    adlc_base::clock::since(start)
        .as_millis()
        .min(u64::MAX as u128) as u64
}

pub(crate) fn log_fields(request: &Value, reply: &Value) -> Map<String, Value> {
    let mut fields = Map::new();
    let mut trace = trace::take();
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let (ms, phases, step) = match active.as_mut() {
            Some(timing) => (
                millis(timing.started),
                std::mem::take(&mut timing.phases),
                timing.step.as_deref(),
            ),
            None => (0, BTreeMap::new(), None),
        };
        fields.insert("ms".into(), json!(ms));
        if request["op"] == "done" {
            for (index, command) in trace.commands.iter_mut().enumerate() {
                let untreed = trace.untreed.get(index).copied().unwrap_or(false);
                if !untreed
                    && let Some(tree) = &trace.tree
                    && command.get("tree").is_none()
                {
                    command["tree"] = json!(tree);
                }
                command["step"] = json!(step);
            }
            fields.insert("phases".into(), json!(phases));
            fields.insert("commands".into(), json!(trace.commands));
            if trace.commands_dropped > 0 {
                fields.insert("commandsDropped".into(), json!(trace.commands_dropped));
            }
            if !trace.every_package.is_empty() {
                fields.insert("everyPackage".into(), json!(trace.every_package));
            }
            if !trace.narrow_fallbacks.is_empty() {
                fields.insert("testNarrowFallback".into(), json!(trace.narrow_fallbacks));
            }
            if let Some(selection) = trace.test_selection {
                fields.insert(
                    "testSelection".into(),
                    json!({
                        "mode": selection.mode,
                        "reason": selection.reason,
                        "ms": selection.ms,
                    }),
                );
            }
        }
    });
    if let Some(code) = reply["refusal"]["code"].as_str() {
        let causes: Vec<_> = if trace.causes.contains(&"run-fields-updated") {
            vec!["run-fields-updated"]
        } else if code != "not-ready" {
            vec![code]
        } else if trace.causes.is_empty() {
            vec!["unclassified"]
        } else {
            trace.causes
        };
        fields.insert("cause".into(), json!(causes[0]));
        if causes.len() > 1 {
            fields.insert("causes".into(), json!(causes));
        }
    }
    fields
}

/// One visit of a step: from the accepted reply that opens the step to the first accepted reply
/// that names another step, or that finishes or stops the run.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Visit {
    /// `None` when the opening line has no `ts`.
    since: Option<u64>,
    /// `None` while the visit is open. `Some(None)` when the closing line has no `ts`.
    until: Option<Option<u64>>,
    /// The time that the run waited for the owner during the visit.
    owner_wait: u64,
}

impl Visit {
    /// The closed visit's length. `None` while it is open, or when an anchor has no `ts`.
    fn wall(&self) -> Option<u64> {
        Some(self.until??.saturating_sub(self.since?))
    }
}

#[derive(Default)]
struct StepTiming {
    entered: bool,
    since: Option<u64>,
    until: Option<Option<u64>>,
    visits: Vec<Visit>,
    core: u64,
    core_unknown: bool,
    build_ms: u64,
    test_ms: u64,
    machine_wait: u64,
    machine_wait_unknown: bool,
    done: u64,
    refused: u64,
    causes: BTreeMap<String, u64>,
    /// Refusals whose line names no cause.
    uncaused: u64,
    commands: BTreeMap<String, u64>,
    commands_unknown: bool,
    /// The time that the run waited for the owner while the step was open.
    owner_wait: u64,
}

impl StepTiming {
    /// Ends the first window, once, and the open visit.
    fn close(&mut self, ts: Option<u64>) {
        self.until.get_or_insert(ts);
        if let Some(visit) = self.visits.last_mut() {
            visit.until.get_or_insert(ts);
        }
    }
}

/// Core time of the `start` lines that open a step while no step is open.
#[derive(Default)]
struct StartTiming {
    seen: bool,
    core: u64,
    core_unknown: bool,
}

impl StartTiming {
    /// The known core time, or `None` without such a line or when one has no `ms`.
    fn adlc_ms(&self) -> Option<u64> {
        (self.seen && !self.core_unknown).then_some(self.core)
    }
}

/// What one pass over a run's log finds.
struct RunTiming {
    steps: BTreeMap<String, StepTiming>,
    start: StartTiming,
    /// The run's open windows: from the first accepted `start`, or from a reply that opens a
    /// step after a finish, to the next finish.
    open: OpenTime,
    /// How the log leaves the run.
    state: RunState,
}

/// How a run's log leaves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// An accepted reply finished it, and no later reply opened a step or stopped it.
    Finished,
    /// An accepted `stop` stopped it, and no later reply opened a step.
    Stopped,
    /// Anything else: the run has not finished or stopped.
    Open,
}

/// The time a run was open, without the time between a finish and the reply that reopens it.
#[derive(Default)]
struct OpenTime {
    /// The start of the open window. `Some(None)` when its line has no `ts`.
    since: Option<Option<u64>>,
    /// The sum of the closed windows.
    total: u64,
    /// True when a window has an anchor without `ts`, or the run opened without a `start`.
    unknown: bool,
}

impl OpenTime {
    /// Opens a window, unless one is open.
    fn open(&mut self, ts: Option<u64>) {
        self.since.get_or_insert(ts);
    }

    /// Closes the open window, if any, at `ts`.
    fn close(&mut self, ts: Option<u64>) {
        if let Some(since) = self.since.take() {
            match since.zip(ts) {
                Some((since, until)) => {
                    self.total = self.total.saturating_add(until.saturating_sub(since));
                }
                None => self.unknown = true,
            }
        }
    }
}

fn step_timings(entries: &[Value]) -> BTreeMap<String, StepTiming> {
    run_timing(entries).steps
}

fn run_timing(entries: &[Value]) -> RunTiming {
    let mut steps = BTreeMap::<String, StepTiming>::new();
    let mut start = StartTiming::default();
    let mut current: Option<String> = None;
    let mut open = OpenTime::default();
    let mut started = false;
    let mut finished_once = false;
    let mut state = RunState::Open;
    // The step and the time of the accepted packet that started waiting for the owner.
    let mut waiting: Option<(String, u64)> = None;
    for entry in entries {
        let Some(op) = entry["request"]["op"].as_str() else {
            continue;
        };
        let reply = &entry["reply"];
        if reply["ok"] == true {
            // An owner wait runs from the packet that waits for the owner to the first accepted
            // reply that waits for the agent, or that stops the run.
            let ts = entry["ts"].as_u64();
            let waits_for_owner = reply["waitingFor"] == "owner" && reply["step"].is_string();
            if waits_for_owner && waiting.is_none() {
                waiting = reply["step"].as_str().map(str::to_owned).zip(ts);
            } else if (reply["waitingFor"] == "agent"
                || (op == "stop" && reply["status"] == "stopped"))
                && let Some((step, since)) = waiting.take()
            {
                let timing = steps.entry(step).or_default();
                let wait = ts.unwrap_or(since).saturating_sub(since);
                timing.owner_wait = timing.owner_wait.saturating_add(wait);
                // The wait opened in the step's latest visit.
                if let Some(visit) = timing.visits.last_mut() {
                    visit.owner_wait = visit.owner_wait.saturating_add(wait);
                }
            }
        }
        let counted = matches!(
            op,
            "start" | "next" | "done" | "answer" | "turn-ended" | "stop"
        );
        let accepted_step = (counted && reply["ok"] == true)
            .then(|| reply["step"].as_str())
            .flatten();
        if op == "start" && reply["ok"] == true && !started {
            started = true;
            open.open(entry["ts"].as_u64());
        }
        let wait = entry["phases"][MACHINE_WAIT].as_u64().unwrap_or(0);
        // A `start` that opens a step runs before the step's wall time starts, so its core
        // time is the run's own, not the step's.
        let opens_from_none = current.is_none() && op == "start" && accepted_step.is_some();
        if opens_from_none {
            start.seen = true;
            match entry["ms"].as_u64() {
                Some(ms) => start.core = start.core.saturating_add(ms.saturating_sub(wait)),
                None => start.core_unknown = true,
            }
        }
        let step = current
            .as_deref()
            .or(accepted_step.filter(|_| !opens_from_none));
        if let Some(step) = step {
            let timing = steps.entry(step.into()).or_default();
            match entry["ms"].as_u64() {
                Some(ms) => timing.core = timing.core.saturating_add(ms.saturating_sub(wait)),
                None => timing.core_unknown = true,
            }
            if op == "done" {
                timing.done += 1;
                if entry["phases"].is_object() {
                    timing.machine_wait = timing.machine_wait.saturating_add(wait);
                } else {
                    timing.machine_wait_unknown = true;
                }
                if let Some(commands) = entry["commands"].as_array() {
                    for command in commands {
                        if let Some(kind) = command["kind"].as_str() {
                            *timing.commands.entry(kind.into()).or_default() += 1;
                        } else {
                            timing.commands_unknown = true;
                        }
                        if let Some(build) = command["buildMs"].as_u64() {
                            timing.build_ms = timing.build_ms.saturating_add(build);
                        }
                        if let Some(test) = command["testMs"].as_u64() {
                            timing.test_ms = timing.test_ms.saturating_add(test);
                        }
                    }
                    if entry["commandsDropped"].as_u64().unwrap_or(0) > 0 {
                        timing.commands_unknown = true;
                    }
                } else {
                    timing.commands_unknown = true;
                }
            }
            if reply.get("refusal").is_some() {
                timing.refused += 1;
                if let Some(causes) = entry["causes"].as_array() {
                    for cause in causes {
                        if let Some(cause) = cause.as_str() {
                            *timing.causes.entry(cause.into()).or_default() += 1;
                        }
                    }
                } else if let Some(cause) = entry["cause"].as_str() {
                    *timing.causes.entry(cause.into()).or_default() += 1;
                } else {
                    timing.uncaused += 1;
                }
            }
        }
        let ts = entry["ts"].as_u64();
        if op == "stop" && reply["status"] == "stopped" {
            state = RunState::Stopped;
            open.close(ts);
            if let Some(previous) = current.take() {
                steps.entry(previous).or_default().close(ts);
            }
        } else if let Some(step) = accepted_step {
            if current.as_deref() != Some(step) {
                if open.since.is_none() {
                    // A reply that opens a step after a finish reopens the run. Without a
                    // finish or a `start` before it, the window has no known start.
                    if !finished_once && !started {
                        open.unknown = true;
                    }
                    open.open(ts);
                }
                state = RunState::Open;
                if let Some(previous) = current.as_deref() {
                    steps.entry(previous.into()).or_default().close(ts);
                }
                let timing = steps.entry(step.into()).or_default();
                if !timing.entered {
                    timing.entered = true;
                    timing.since = ts;
                }
                timing.visits.push(Visit {
                    since: ts,
                    until: None,
                    owner_wait: 0,
                });
                current = Some(step.into());
            }
        } else if counted
            && reply["ok"] == true
            && (reply["finished"] == true
                || reply["status"] == "finished"
                || (reply.get("step") == Some(&Value::Null)
                    && reply["position"]
                        .as_array()
                        .is_some_and(|p| p.len() == 2 && p[0] == p[1])))
        {
            // A later reply that repeats the finish does not move it: the window is closed.
            open.close(ts);
            finished_once = true;
            if state == RunState::Open {
                state = RunState::Finished;
            }
            if let Some(previous) = current.take() {
                steps.entry(previous).or_default().close(ts);
            }
        }
    }
    RunTiming {
        steps,
        start,
        open,
        state,
    }
}

/// Core time of the `start` request that opened the run's first step, for `status`.
/// `None` without such a line, or when it has no `ms`.
pub(crate) fn start_adlc(entries: &[Value]) -> Option<u64> {
    run_timing(entries).start.adlc_ms()
}

/// The closing boundary of a run, if one was recorded (the first finish/stop, for late-usage checks).
pub(crate) fn finish_time(entries: &[Value]) -> Option<u64> {
    entries
        .iter()
        .find(|e| is_finish_entry(e))
        .and_then(|e| e["ts"].as_u64())
}

fn is_finish_entry(e: &Value) -> bool {
    let op = e["request"]["op"].as_str().unwrap_or("");
    let r = &e["reply"];
    r["ok"] == true
        && (op == "stop" && r["status"] == "stopped"
            || matches!(
                op,
                "start" | "next" | "done" | "answer" | "turn-ended" | "approve" | "leader-answer"
            ) && (r["finished"] == true
                || r["status"] == "finished"
                || r.get("step") == Some(&Value::Null)
                    && r["position"]
                        .as_array()
                        .is_some_and(|p| p.len() == 2 && p[0] == p[1])))
}

/// The latest closing boundary of a run whose log leaves it finished or stopped.
fn latest_finish_time(entries: &[Value]) -> Option<u64> {
    entries
        .iter()
        .rev()
        .find(|e| is_finish_entry(e))
        .and_then(|e| e["ts"].as_u64())
}

type Windows = Vec<(String, u64, u64)>;

/// Every visit window of every step in the run log, in chronological order, and the closing
/// boundary when the log leaves the run finished or stopped. Reopened visits of a step each get
/// their own window so spend in a reopened round is attributed to that step and its role.
pub(crate) fn windows(entries: &[Value], now: u64) -> Option<(Windows, Option<u64>)> {
    let run = run_timing(entries);
    let finished = match run.state {
        RunState::Finished | RunState::Stopped => latest_finish_time(entries),
        RunState::Open => None,
    };
    let now = finished.unwrap_or(now);
    let mut windows = Vec::new();
    for (step, timing) in run.steps {
        for visit in timing.visits {
            let since = visit.since?;
            let until = visit.until.unwrap_or(Some(now))?;
            windows.push((step.clone(), since, until));
        }
    }
    windows.sort_by_key(|(_, since, _)| *since);
    Some((windows, finished))
}

pub(crate) fn summary(entries: &[Value], now: u64) -> Value {
    let base_sync = base_sync_times(entries);
    Value::Object(step_timings(entries).into_iter().map(|(step, timing)| {
        let wall = timing.since.zip(timing.until.unwrap_or(Some(now)))
            .map(|(since, until)| until.saturating_sub(since));
        let base_sync_ms = base_sync.get(&step).cloned().flatten();
        (step, json!({
            "wallMs": wall,
            "adlcMs": if timing.core_unknown { None } else { Some(timing.core) },
            "machineWaitMs": if timing.machine_wait_unknown { None } else { Some(timing.machine_wait) },
            "baseSyncMs": base_sync_ms,
            "done": timing.done, "refused": timing.refused,
            "causes": if timing.uncaused > 0 { Value::Null } else { json!(timing.causes) },
            "commands": if timing.commands_unknown { Value::Null } else { json!(timing.commands) },
        }))
    }).collect())
}

/// The sum of each step's `base-sync` event `ms`. A step without an event is absent; an event
/// without `ms` gives `None` for its step.
fn base_sync_times(entries: &[Value]) -> BTreeMap<String, Option<u64>> {
    let mut times: BTreeMap<String, Option<u64>> = BTreeMap::new();
    for entry in entries {
        if entry["event"] != "base-sync" {
            continue;
        }
        let Some(step) = entry["step"].as_str() else {
            continue;
        };
        let slot = times.entry(step.to_owned()).or_insert(Some(0));
        match entry["ms"].as_u64() {
            Some(ms) => {
                if let Some(sum) = slot.as_mut() {
                    *sum = sum.saturating_add(ms);
                }
            }
            None => *slot = None,
        }
    }
    times
}

/// One round of a step: the time from the packet that opens it to the reply that leaves it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Round {
    pub started_at: Option<u64>,
    /// `None` when an anchor has no `ts`.
    pub wall_ms: Option<u64>,
}

/// What the run record keeps of one step (contract §7.2, "Run stats").
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StepStats {
    pub step: String,
    pub rounds: Vec<Round>,
    /// The sum of the rounds. `None` when a round has no known length.
    pub wall_ms: Option<u64>,
    pub owner_wait_ms: u64,
    /// `None` when a line of the step has no `ms`.
    pub adlc_ms: Option<u64>,
    /// The build and test time of the step's test and baseline commands.
    pub build_ms: u64,
    pub test_ms: u64,
    /// The refusals by cause. `unknown` counts the refusals whose line names no cause.
    pub refusals: BTreeMap<String, u64>,
}

/// The steps of one run in the order of their first round. A round that is open at `now` runs
/// to `now`.
pub(crate) fn step_stats(entries: &[Value], now: u64) -> Vec<StepStats> {
    let mut stats: Vec<(u64, StepStats)> = run_timing(entries)
        .steps
        .into_iter()
        .filter(|(_, timing)| !timing.visits.is_empty())
        .map(|(step, timing)| {
            let rounds: Vec<Round> = timing
                .visits
                .iter()
                .map(|visit| Round {
                    started_at: visit.since,
                    wall_ms: visit
                        .since
                        .zip(visit.until.unwrap_or(Some(now)))
                        .map(|(since, until)| until.saturating_sub(since)),
                })
                .collect();
            let wall_ms = rounds
                .iter()
                .try_fold(0u64, |sum, round| Some(sum.saturating_add(round.wall_ms?)));
            let mut refusals = timing.causes;
            if timing.uncaused > 0 {
                refusals.insert("unknown".into(), timing.uncaused);
            }
            let first = timing.since.unwrap_or(0);
            (
                first,
                StepStats {
                    step,
                    rounds,
                    wall_ms,
                    owner_wait_ms: timing.owner_wait,
                    adlc_ms: (!timing.core_unknown).then_some(timing.core),
                    build_ms: timing.build_ms,
                    test_ms: timing.test_ms,
                    refusals,
                },
            )
        })
        .collect();
    stats.sort_by_key(|(first, _)| *first);
    stats.into_iter().map(|(_, stats)| stats).collect()
}

/// One step's visits and time in one run, for `stats` (contract §7.1).
#[derive(Debug, Clone, PartialEq)]
pub struct StepVisits {
    pub visits: u64,
    /// The sum of the visits' wall time. `None` when a visit is open or an anchor has no `ts`.
    pub wall_ms: Option<u64>,
    /// The sum of the known `ms`, without the machine-lock wait.
    pub adlc_ms: u64,
    /// False when a line of the step has no `ms`.
    pub adlc_complete: bool,
    /// The build and test time of the step's test and baseline commands.
    pub build_ms: u64,
    pub test_ms: u64,
    pub refused: u64,
    pub causes: BTreeMap<String, u64>,
    /// Refusals whose line names no cause.
    pub uncaused: u64,
}

/// One run's steps and its time from `start` to finish, as `stats` reads them.
#[derive(Debug, Clone, PartialEq)]
pub struct RunVisits {
    pub steps: BTreeMap<String, StepVisits>,
    /// How the log leaves the run.
    pub state: RunState,
    /// The time the run was open: from the first accepted `start` to a finish, and from each
    /// reply that reopens it to the next finish. The time between a finish and a reopen counts
    /// in no window. `None` when an anchor has no `ts`, or the run opened without a `start`.
    pub run_ms: Option<u64>,
    /// Core time of the `start` that opened the first step, without the machine-lock wait.
    /// 0 without such a line.
    pub start_adlc_ms: u64,
    /// False when that line has no `ms`.
    pub start_adlc_complete: bool,
}

/// Every visit of every step of one run's log, with the anchors of [`summary`].
/// One closed visit of a step in a finished run, for the typical step times of the dashboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisitTime {
    pub step: String,
    /// True for the second and each later visit of the step in the run.
    pub later: bool,
    /// The visit's wall time without the time that the run waited for the owner in it.
    pub active_ms: u64,
}

/// The closed visits of a finished run whose anchors have a `ts`, in no set order. `None` when
/// the log does not leave the run finished: a stopped or open run has visits that were cut
/// short or that still run.
pub fn visit_times(entries: &[Value]) -> Option<Vec<VisitTime>> {
    let run = run_timing(entries);
    if run.state != RunState::Finished {
        return None;
    }
    let mut times = Vec::new();
    for (step, timing) in run.steps {
        for (index, visit) in timing.visits.iter().enumerate() {
            if let Some(wall) = visit.wall() {
                times.push(VisitTime {
                    step: step.clone(),
                    later: index > 0,
                    active_ms: wall.saturating_sub(visit.owner_wait),
                });
            }
        }
    }
    Some(times)
}

pub fn visits(entries: &[Value]) -> RunVisits {
    let run = run_timing(entries);
    let steps = run
        .steps
        .into_iter()
        .filter(|(_, timing)| !timing.visits.is_empty())
        .map(|(step, timing)| {
            let wall_ms = timing
                .visits
                .iter()
                .map(Visit::wall)
                .try_fold(0u64, |sum, wall| Some(sum.saturating_add(wall?)));
            let visits = StepVisits {
                visits: timing.visits.len() as u64,
                wall_ms,
                adlc_ms: timing.core,
                adlc_complete: !timing.core_unknown,
                build_ms: timing.build_ms,
                test_ms: timing.test_ms,
                refused: timing.refused,
                causes: timing.causes,
                uncaused: timing.uncaused,
            };
            (step, visits)
        })
        .collect();
    let run_ms = (!run.open.unknown).then_some(run.open.total);
    RunVisits {
        steps,
        state: run.state,
        run_ms,
        start_adlc_ms: run.start.core,
        start_adlc_complete: !run.start.core_unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_lock_wait_is_not_core_time() {
        let entries = vec![
            json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"step":"build"},"ms":2}),
            json!({"ts":20,"request":{"op":"done"},"reply":{"ok":true,"step":"build"},"ms":1500,"phases":{"check":400,"machine-wait":1000},"commands":[]}),
        ];
        let build = &summary(&entries, 30)["build"];
        assert_eq!(build["adlcMs"], 500);
        assert_eq!(build["machineWaitMs"], 1000);
        let old = vec![
            json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"step":"build"},"ms":2}),
            json!({"ts":20,"request":{"op":"done"},"reply":{"ok":true,"step":"build"},"ms":9}),
        ];
        assert!(summary(&old, 30)["build"]["machineWaitMs"].is_null());
    }

    #[test]
    fn step_summary_keeps_the_first_packet_anchor_and_attributes_done_to_its_open_step() {
        let entries = vec![
            json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"step":"build"},"ms":2}),
            json!({"ts":15,"request":{"op":"next"},"reply":{"ok":true,"step":"build"},"ms":3}),
            json!({"ts":20,"request":{"op":"done","step":"review"},"reply":{"ok":false,"refusal":{"code":"not-ready"}},"ms":4,"commands":[],"cause":"test-failed","causes":["test-failed","check-failed"]}),
            json!({"ts":30,"request":{"op":"status"},"reply":{"ok":true,"step":"review"},"ms":1}),
            json!({"ts":40,"request":{"op":"done"},"reply":{"ok":true,"step":"review"},"ms":5,"commands":[{"kind":"test"},{"kind":"check"}],"commandsDropped":0}),
            json!({"ts":50,"request":{"op":"done"},"reply":{"ok":true,"step":null,"position":[2,2]},"ms":6,"commands":[]}),
            json!({"ts":90,"request":{"op":"next"},"reply":{"ok":true,"step":null,"finished":true},"ms":1}),
        ];
        assert_eq!(
            summary(&entries, 100),
            json!({
                "build":{"wallMs":30,"adlcMs":13,"machineWaitMs":null,"baseSyncMs":null,"done":2,"refused":1,
                    "causes":{"test-failed":1,"check-failed":1},"commands":{"test":1,"check":1}},
                "review":{"wallMs":10,"adlcMs":6,"machineWaitMs":null,"baseSyncMs":null,"done":1,"refused":0,"causes":{},"commands":{}}
            })
        );
        // The `start` that opened build ran before build's wall time, so it is its own.
        assert_eq!(start_adlc(&entries), Some(2));
    }

    #[test]
    fn the_base_sync_has_its_own_time() {
        let entries = vec![
            json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"step":"build"},"ms":2}),
            json!({"ts":15,"request":{"op":"done"},"reply":{"ok":true,"step":"pull-request"},"ms":1,"commands":[]}),
            json!({"ts":16,"event":"base-sync","step":"pull-request","result":"updated","ms":40}),
            json!({"ts":20,"event":"base-sync","step":"pull-request","result":"conflict","ms":60}),
            json!({"ts":25,"event":"base-sync","step":"pull-request","result":"resolved","ms":7}),
        ];
        let got = summary(&entries, 100);
        assert_eq!(got["pull-request"]["baseSyncMs"], 107);
        assert!(got["build"]["baseSyncMs"].is_null());
        let missing = vec![
            json!({"ts":15,"request":{"op":"done"},"reply":{"ok":true,"step":"pull-request"},"ms":1,"commands":[]}),
            json!({"ts":16,"event":"base-sync","step":"pull-request","result":"failed"}),
        ];
        assert!(summary(&missing, 100)["pull-request"]["baseSyncMs"].is_null());
    }

    #[test]
    fn a_stop_ends_the_open_step() {
        let entries = vec![
            json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"step":"build"},"ms":1}),
            json!({"ts":40,"request":{"op":"stop"},"reply":{"ok":true,"status":"stopped","step":"build"},"ms":1}),
        ];
        assert_eq!(summary(&entries, 10_000)["build"]["wallMs"], 30);
    }

    #[test]
    fn missing_measurements_and_dropped_commands_stay_unknown() {
        let entries = vec![
            json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"step":"build"}}),
            json!({"ts":20,"request":{"op":"done"},"reply":{"ok":false,"refusal":{"code":"not-ready"}},"commands":[],"commandsDropped":1}),
            json!({"request":{"op":"done"},"reply":{"ok":true,"step":"review"},"ms":1,"commands":[]}),
        ];
        assert_eq!(start_adlc(&entries), None);
        let summary = summary(&entries, 100);
        assert_eq!(summary["build"]["done"], 2);
        for field in ["wallMs", "adlcMs", "causes", "commands"] {
            assert!(summary["build"][field].is_null(), "{field}: {summary}");
        }
        assert!(summary["review"]["wallMs"].is_null());
    }

    #[test]
    fn request_scopes_clear_phases_commands_and_causes_even_after_unwinding() {
        let _ = std::panic::catch_unwind(|| {
            scope(|| {
                phase("check", || trace::cause("test-failed"));
                panic!("Synthetic request unwind");
            })
        });
        scope(|| {
            let fields = log_fields(
                &json!({"op":"done"}),
                &json!({"ok":false,"refusal":{"code":"not-ready"}}),
            );
            assert_eq!(fields["phases"], json!({}));
            assert_eq!(fields["commands"], json!([]));
            assert_eq!(fields["cause"], "unclassified");
        });
        scope(|| {
            phase("check", || trace::cause("check-failed"));
            trace::cause("test-failed");
            trace::cause("check-failed");
            let fields = log_fields(
                &json!({"op":"done"}),
                &json!({"ok":false,"refusal":{"code":"not-ready"}}),
            );
            assert_eq!(fields["cause"], "check-failed");
            assert_eq!(fields["causes"], json!(["check-failed", "test-failed"]));
        });
        scope(|| {
            assert_eq!(
                log_fields(&json!({"op":"done"}), &json!({"ok":true}))["phases"],
                json!({})
            );
        });
        scope(|| {
            trace::every_package("dependents");
            trace::every_package("dependents");
            let fields = log_fields(&json!({"op":"done"}), &json!({"ok":true}));
            assert_eq!(fields["everyPackage"], json!(["dependents"]));
        });
        scope(|| {
            trace::every_package("program-starters");
            let fields = log_fields(&json!({"op":"status"}), &json!({"ok":true}));
            assert!(fields.get("everyPackage").is_none());
        });
        scope(|| {
            let fields = log_fields(&json!({"op":"done"}), &json!({"ok":true}));
            assert!(fields.get("everyPackage").is_none());
        });
        scope(|| {
            trace::narrow_fallback("not-one-package");
            trace::narrow_fallback("not-one-package");
            trace::narrow_fallback("file-category");
            let fields = log_fields(&json!({"op":"done"}), &json!({"ok":true}));
            assert_eq!(
                fields["testNarrowFallback"],
                json!(["not-one-package", "file-category"])
            );
        });
        scope(|| {
            trace::narrow_fallback("runner-form");
            let fields = log_fields(&json!({"op":"status"}), &json!({"ok":true}));
            assert!(fields.get("testNarrowFallback").is_none());
        });
        scope(|| {
            let fields = log_fields(&json!({"op":"done"}), &json!({"ok":true}));
            assert!(fields.get("testNarrowFallback").is_none());
        });
        scope(|| {
            trace::test_selection("configured", Some("broad-tests-ci"), 12);
            let fields = log_fields(&json!({"op":"done"}), &json!({"ok":true}));
            assert_eq!(
                fields["testSelection"],
                json!({"mode":"configured","reason":"broad-tests-ci","ms":12})
            );
        });
        scope(|| {
            trace::test_selection("related", None, 3);
            let fields = log_fields(&json!({"op":"done"}), &json!({"ok":true}));
            assert_eq!(
                fields["testSelection"],
                json!({"mode":"related","reason":null,"ms":3})
            );
        });
        scope(|| {
            trace::test_selection("related", None, 3);
            let fields = log_fields(&json!({"op":"status"}), &json!({"ok":true}));
            assert!(fields.get("testSelection").is_none());
        });
        scope(|| {
            let fields = log_fields(&json!({"op":"done"}), &json!({"ok":true}));
            assert!(fields.get("testSelection").is_none());
        });
    }
}
