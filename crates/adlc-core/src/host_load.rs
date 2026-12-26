//! Run conditions: how busy the machine was when a step opened (contract §7.2, "Run
//! conditions"). The core records them in `<run dir>/host.jsonl` for later timing analysis.
//!
//! This is data only. No decision reads it, and it can never make a request fail: each
//! sample runs under `catch_unwind`, drops values that are not finite, and ignores write
//! errors. A missing field means unknown.

use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::io::{self, Write as _};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// The file of samples in the run folder.
pub const FILE: &str = "host.jsonl";
/// A run whose `log.jsonl` changed within this time counts as active.
const ACTIVE_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The most folders that pass the time filter. With more, the counts are unknown.
const MAX_FOLDERS: usize = 50;
/// The requests whose accepted reply opens a step.
const OPS: [&str; 5] = ["start", "next", "done", "answer", "turn-ended"];

/// One sample of the machine and of the repository's other runs. Each field is optional on
/// its own.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    /// The one-minute load average.
    pub load1: Option<f64>,
    /// The CPUs that the process can use.
    pub cpus: Option<u64>,
    /// Other runs of the repository with a live `done` check.
    pub other_checks: Option<u64>,
    /// Other open runs of the repository whose log changed in the last 10 minutes.
    pub other_active: Option<u64>,
}

impl Sample {
    /// The sample without values that are not valid, or `None` when nothing is left.
    fn clean(self) -> Option<Self> {
        let clean = Self {
            load1: self.load1.filter(|load| load.is_finite() && *load >= 0.0),
            cpus: self.cpus.filter(|cpus| *cpus > 0),
            ..self
        };
        (clean != Self::default()).then_some(clean)
    }

    /// The load for each CPU, not rounded.
    pub(crate) fn load_per_cpu(&self) -> Option<f64> {
        let ratio = self.load1? / self.cpus? as f64;
        ratio.is_finite().then_some(ratio)
    }

    /// What the run record keeps: the load for each CPU, rounded to 0.1, and the counts. No raw
    /// load and no CPU count. `None` when nothing is known.
    pub(crate) fn conditions(&self) -> Option<Value> {
        let mut out = Map::new();
        if let Some(ratio) = self.load_per_cpu() {
            out.insert("loadPerCpu".into(), json!((ratio * 10.0).round() / 10.0));
        }
        if let Some(count) = self.other_checks {
            out.insert("otherChecks".into(), json!(count));
        }
        if let Some(count) = self.other_active {
            out.insert("otherActive".into(), json!(count));
        }
        (!out.is_empty()).then_some(Value::Object(out))
    }

    fn fields(&self, line: &mut Map<String, Value>) {
        if let Some(load) = self.load1 {
            line.insert("load1".into(), json!(load));
        }
        if let Some(cpus) = self.cpus {
            line.insert("cpus".into(), json!(cpus));
        }
        if let Some(count) = self.other_checks {
            line.insert("otherChecks".into(), json!(count));
        }
        if let Some(count) = self.other_active {
            line.insert("otherActive".into(), json!(count));
        }
    }

    /// Reads the sample fields of a `host.jsonl` line. A field that is not valid is unknown.
    fn from_line(line: &Value) -> Option<Self> {
        Self {
            load1: line["load1"].as_f64(),
            cpus: line["cpus"].as_u64(),
            other_checks: line["otherChecks"].as_u64(),
            other_active: line["otherActive"].as_u64(),
        }
        .clean()
    }
}

thread_local! {
    /// The sample that a `done` took before its check, until the request logs its line.
    static BEFORE_CHECK: RefCell<Option<Sample>> = const { RefCell::new(None) };
}

/// A test's source of samples.
#[cfg(feature = "quiet-host")]
pub type Source = Box<dyn Fn() -> Option<Sample>>;

#[cfg(feature = "quiet-host")]
thread_local! {
    static INJECTED: RefCell<Option<Source>> = const { RefCell::new(None) };
}

/// Makes [`sample`] on this thread return what `source` returns. A test build samples nothing
/// without it, so a busy machine cannot change a test. `None` restores that.
#[cfg(feature = "quiet-host")]
pub fn inject(source: Option<Source>) {
    INJECTED.with(|injected| *injected.borrow_mut() = source);
}

/// A sample for the run `run` in the run store `runs`. `None` when nothing is known or the
/// sampler fails in any way.
fn sample(runs: &Path, run: &str) -> Option<Sample> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| raw_sample(runs, run)))
        .ok()
        .flatten()
        .and_then(Sample::clean)
}

/// The injected sample of a test build, or the machine's own sample in a normal build.
fn raw_sample(runs: &Path, run: &str) -> Option<Sample> {
    if cfg!(feature = "quiet-host") {
        return injected();
    }
    let (other_checks, other_active) = counts(
        runs,
        run,
        adlc_base::clock::system_now(),
        adlc_packs::steps::STEP_BUDGET,
    );
    Some(Sample {
        other_checks,
        other_active,
        ..machine()
    })
}

/// The one-minute load and the CPU count of the machine, without the run counts.
fn machine() -> Sample {
    Sample {
        load1: load_for(
            std::env::consts::OS,
            || std::fs::read_to_string("/proc/loadavg").ok(),
            mac_load,
        ),
        cpus: std::thread::available_parallelism()
            .ok()
            .map(|cpus| cpus.get() as u64),
        ..Sample::default()
    }
}

/// The load for each CPU of the machine now, not rounded: what the dashboard warns about.
/// `None` when it is unknown or the sampler fails in any way. A test build reads the injected
/// sample, as [`sample`] does.
pub(crate) fn load_per_cpu_now() -> Option<f64> {
    std::panic::catch_unwind(|| {
        if cfg!(feature = "quiet-host") {
            injected()
        } else {
            Some(machine())
        }
    })
    .ok()
    .flatten()
    .and_then(Sample::clean)?
    .load_per_cpu()
}

#[cfg(feature = "quiet-host")]
fn injected() -> Option<Sample> {
    INJECTED.with(|injected| injected.borrow().as_ref().and_then(|source| source()))
}

#[cfg(not(feature = "quiet-host"))]
fn injected() -> Option<Sample> {
    None
}

/// The one-minute load on `os`: from `/proc/loadavg` text on Linux, from `getloadavg` on
/// macOS, and unknown elsewhere, such as on Windows.
fn load_for(
    os: &str,
    proc_loadavg: impl FnOnce() -> Option<String>,
    getloadavg: impl FnOnce() -> Option<f64>,
) -> Option<f64> {
    match os {
        "linux" | "android" => parse_loadavg(&proc_loadavg()?),
        "macos" => getloadavg(),
        _ => None,
    }
    .filter(|load| load.is_finite() && *load >= 0.0)
}

/// The first field of `/proc/loadavg`.
fn parse_loadavg(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse().ok()
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn mac_load() -> Option<f64> {
    let mut loads = [0f64; 3];
    // SAFETY: `getloadavg` is the boundary with the C library. It writes at most `nelem`
    // doubles, and the buffer holds 3.
    let got = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
    (got >= 1).then_some(loads[0])
}

#[cfg(not(target_os = "macos"))]
fn mac_load() -> Option<f64> {
    None
}

/// The other runs in `runs` beside `run`: those with a `done-running.json` that changed within
/// `check_window` of `now`, and the open runs with a `log.jsonl` that changed in the last 10
/// minutes. A count is `None` when the scan cannot finish, or when more than 50 folders pass
/// the time filter. The filter needs only a file stat. Only a folder that passes gets its
/// `state.json` read.
fn counts(
    runs: &Path,
    run: &str,
    now: SystemTime,
    check_window: Duration,
) -> (Option<u64>, Option<u64>) {
    scan(runs, run, now, check_window)
        .map_or((None, None), |(checks, active)| (Some(checks), active))
}

fn scan(
    runs: &Path,
    run: &str,
    now: SystemTime,
    check_window: Duration,
) -> Option<(u64, Option<u64>)> {
    let recent = |path: &Path, window: Duration| -> Option<bool> {
        match std::fs::metadata(path) {
            Ok(meta) => {
                let changed = meta.modified().ok()?;
                Some(
                    now.duration_since(changed)
                        .map_or(true, |age| age <= window),
                )
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(false),
            Err(_) => None,
        }
    };
    let mut passed = Vec::new();
    for entry in std::fs::read_dir(runs).ok()? {
        let entry = entry.ok()?;
        if entry.file_name() == run || !entry.file_type().ok()?.is_dir() {
            continue;
        }
        let folder = entry.path();
        let checking = recent(&folder.join(crate::done_running::FILE), check_window)?;
        let active = recent(&folder.join(crate::state::LOG_FILE), ACTIVE_WINDOW)?;
        if checking || active {
            passed.push((folder, checking, active));
            if passed.len() > MAX_FOLDERS {
                return None;
            }
        }
    }
    let checks = passed.iter().filter(|(_, checking, _)| *checking).count() as u64;
    let mut active = 0u64;
    for (folder, _, recent_log) in &passed {
        if !recent_log {
            continue;
        }
        let state = std::fs::read_to_string(folder.join("state.json")).ok();
        let status = state
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|state| state["status"].as_str().map(str::to_owned));
        match status.as_deref() {
            Some("finished" | "stopped") => {}
            Some(_) => active += 1,
            None => return Some((checks, None)),
        }
    }
    Some((checks, Some(active)))
}

/// Takes the sample before a `done` check. Only the first one of a request counts.
pub(crate) fn before_check(dir: &Path) {
    let Some((runs, run)) = place(dir) else {
        return;
    };
    let taken = BEFORE_CHECK.with(|before| before.borrow().is_some());
    if !taken {
        let sample = sample(runs, &run);
        BEFORE_CHECK.with(|before| *before.borrow_mut() = sample);
    }
}

/// True when the sample that this `done` took before its check shows a busy machine: a load of
/// [`crate::dashboard::HEAVY_LOAD`] or more for each CPU, or another live check of the
/// repository. False when the sample is unknown.
pub(crate) fn busy_before_check() -> bool {
    BEFORE_CHECK.with(|before| {
        before.borrow().is_some_and(|sample| {
            sample
                .load_per_cpu()
                .is_some_and(|load| load >= crate::dashboard::HEAVY_LOAD)
                || sample.other_checks.is_some_and(|checks| checks > 0)
        })
    })
}

/// Forgets a sample that an earlier request took and did not log.
pub(crate) fn forget() {
    BEFORE_CHECK.with(|before| before.borrow_mut().take());
}

/// The run store and the run id of the run folder `dir`.
fn place(dir: &Path) -> Option<(&Path, String)> {
    Some((dir.parent()?, dir.file_name()?.to_str()?.to_owned()))
}

/// Records the samples of a logged request line, at the line's `ts`. Only an accepted reply to
/// `start`, `next`, `done`, `answer` or `turn-ended` that names a step gets one. A `done` gets
/// a sample from before its check, when it ran one, and one from after it. Nothing here can
/// fail the request.
pub(crate) fn record(dir: &Path, ts: u64, request: &Value, reply: &Value) {
    let before = BEFORE_CHECK.with(|before| before.borrow_mut().take());
    let Some(op) = request["op"].as_str().filter(|op| OPS.contains(op)) else {
        return;
    };
    let Some(step) = reply["step"].as_str().filter(|_| reply["ok"] == true) else {
        return;
    };
    let Some((runs, run)) = place(dir) else {
        return;
    };
    let line = |when: Option<&str>, sample: Option<Sample>| {
        let mut line = Map::new();
        line.insert("ts".into(), json!(ts));
        line.insert("op".into(), json!(op));
        line.insert("step".into(), json!(step));
        if let Some(when) = when {
            line.insert("when".into(), json!(when));
        }
        sample?.fields(&mut line);
        Some(format!("{}\n", Value::Object(line)))
    };
    let lines: String = if op == "done" {
        [
            line(Some("before"), before),
            line(Some("after"), sample(runs, &run)),
        ]
        .into_iter()
        .flatten()
        .collect()
    } else {
        line(None, sample(runs, &run)).unwrap_or_default()
    };
    if lines.is_empty() {
        return;
    }
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(FILE))
        .and_then(|mut file| file.write_all(lines.as_bytes()));
}

/// The samples of the run in `dir`, by `ts` and step. A line that is not valid is skipped. A
/// sample from before a check is left out: a step that a `done` opens takes the sample from
/// after the check.
pub(crate) fn read(dir: &Path) -> Samples {
    let text = std::fs::read_to_string(dir.join(FILE)).unwrap_or_default();
    let mut samples = Samples::default();
    for line in text.lines() {
        let Ok(line) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let (Some(ts), Some(step)) = (line["ts"].as_u64(), line["step"].as_str()) else {
            continue;
        };
        if line.get("when").is_some_and(|when| when != "after") {
            continue;
        }
        if let Some(sample) = Sample::from_line(&line) {
            samples.0.insert((ts, step.to_owned()), sample);
        }
    }
    samples
}

/// The samples of one run, by the `ts` of the line that took them and the step it opens.
#[derive(Debug, Default)]
pub(crate) struct Samples(std::collections::BTreeMap<(u64, String), Sample>);

impl Samples {
    /// The sample of the line at `ts` that opened `step`.
    pub(crate) fn at(&self, ts: Option<u64>, step: &str) -> Option<&Sample> {
        self.0.get(&(ts?, step.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File, FileTimes};

    #[test]
    fn the_load_reader_takes_only_finite_values_from_supported_systems() {
        let mac = || Some(2.5);
        for (name, os, text, expected) in [
            (
                "linux",
                "linux",
                Some("0.52 0.40 0.30 1/200 123\n"),
                Some(0.52),
            ),
            ("android", "android", Some("3 2 1 1/2 3"), Some(3.0)),
            ("linux empty", "linux", Some(""), None),
            ("linux unreadable", "linux", None, None),
            ("linux text", "linux", Some("busy 0.4"), None),
            ("linux nan", "linux", Some("NaN 0.4 0.3"), None),
            ("linux infinite", "linux", Some("inf 0.4 0.3"), None),
            ("linux negative", "linux", Some("-1 0.4 0.3"), None),
            ("macos", "macos", None, Some(2.5)),
            ("windows", "windows", Some("0.52 0.4 0.3"), None),
        ] {
            let got = load_for(os, || text.map(str::to_owned), mac);
            assert_eq!(got, expected, "{name}");
        }
        assert_eq!(load_for("macos", || None, || Some(f64::NAN)), None);
    }

    #[test]
    fn a_sample_drops_values_that_are_not_valid() {
        for (name, raw, expected) in [
            (
                "nan load",
                Sample {
                    load1: Some(f64::NAN),
                    cpus: Some(4),
                    ..Sample::default()
                },
                Some(Sample {
                    cpus: Some(4),
                    ..Sample::default()
                }),
            ),
            (
                "infinite load and no cpus",
                Sample {
                    load1: Some(f64::INFINITY),
                    cpus: Some(0),
                    ..Sample::default()
                },
                None,
            ),
            ("nothing", Sample::default(), None),
        ] {
            assert_eq!(raw.clean(), expected, "{name}");
        }
        let ratio = Sample {
            load1: Some(3.96),
            cpus: Some(4),
            ..Sample::default()
        };
        assert_eq!(ratio.conditions(), Some(json!({"loadPerCpu": 1.0})));
        assert!(ratio.load_per_cpu().unwrap() < 1.0);
    }

    fn touch(path: &Path, age: Duration, now: SystemTime) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let file = File::options()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.set_times(FileTimes::new().set_modified(now - age))
            .unwrap();
    }

    fn run(runs: &Path, name: &str, status: &str) -> std::path::PathBuf {
        let folder = runs.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("state.json"),
            json!({"status": status}).to_string(),
        )
        .unwrap();
        folder
    }

    #[test]
    fn other_runs_count_only_when_the_scan_can_finish() {
        let budget = Duration::from_secs(30 * 60);
        // Each row builds the run store and expects (otherChecks, otherActive).
        type Build = fn(&Path, SystemTime);
        type Counts = (Option<u64>, Option<u64>);
        let rows: [(&str, Build, Counts); 10] = [
            ("no other run", |_, _| {}, (Some(0), Some(0))),
            (
                "a live marker",
                |runs, now| {
                    let f = run(runs, "T-B", "open");
                    touch(&f.join("done-running.json"), Duration::from_secs(5), now);
                },
                (Some(1), Some(0)),
            ),
            (
                "a stale marker",
                |runs, now| {
                    let f = run(runs, "T-B", "open");
                    touch(&f.join("done-running.json"), Duration::from_secs(7200), now);
                },
                (Some(0), Some(0)),
            ),
            (
                "an active log",
                |runs, now| {
                    let f = run(runs, "T-B", "open");
                    touch(&f.join("log.jsonl"), Duration::from_secs(5), now);
                },
                (Some(0), Some(1)),
            ),
            (
                "an idle log",
                |runs, now| {
                    let f = run(runs, "T-B", "open");
                    touch(&f.join("log.jsonl"), Duration::from_secs(3600), now);
                },
                (Some(0), Some(0)),
            ),
            (
                "finished and stopped runs",
                |runs, now| {
                    for (name, status) in [("T-B", "finished"), ("T-C", "stopped")] {
                        let f = run(runs, name, status);
                        touch(&f.join("log.jsonl"), Duration::from_secs(5), now);
                    }
                },
                (Some(0), Some(0)),
            ),
            (
                "an unreadable folder",
                |runs, now| {
                    let f = runs.join("T-B");
                    fs::create_dir_all(f.join("state.json")).unwrap();
                    touch(&f.join("log.jsonl"), Duration::from_secs(5), now);
                },
                (Some(0), None),
            ),
            (
                "the current run",
                |runs, now| {
                    let f = run(runs, "T-A", "open");
                    touch(&f.join("log.jsonl"), Duration::from_secs(5), now);
                    touch(&f.join("done-running.json"), Duration::from_secs(5), now);
                },
                (Some(0), Some(0)),
            ),
            (
                "more than 50 folders pass",
                |runs, now| {
                    for n in 0..60 {
                        let f = run(runs, &format!("T-{n:02}"), "finished");
                        touch(&f.join("log.jsonl"), Duration::from_secs(5), now);
                    }
                    // The one active run may come after the first 50 folders.
                    let f = run(runs, "T-ZZ", "open");
                    touch(&f.join("log.jsonl"), Duration::from_secs(5), now);
                },
                (None, None),
            ),
            (
                "a missing run store",
                |runs, _| fs::remove_dir(runs).unwrap(),
                (None, None),
            ),
        ];
        for (name, build, expected) in rows {
            let root = adlc_conformance::fixture::Scratch::temp("host-load-counts");
            let runs = root.path.join("runs");
            fs::create_dir_all(&runs).unwrap();
            let now = SystemTime::now();
            build(&runs, now);
            assert_eq!(counts(&runs, "T-A", now, budget), expected, "{name}");
        }
    }
}
