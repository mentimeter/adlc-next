//! How long the passing checks of each step took in earlier `done` calls of this repository,
//! and the estimate that `status` gives from them (contract §7.2, "`status`: a running check").
//!
//! The record is a measurement, never evidence. A failed read or write changes no check and
//! no reply: the estimate is then absent.
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// The record in the adlc-next folder of the shared git folder.
pub(crate) const FILE: &str = "check-times.json";
const SCHEMA: &str = "adlc.check-times/1";
/// The most check times kept for one step. Older ones drop first.
const PER_STEP: usize = 15;
/// The most steps that the record keeps. A new step beyond this limit is not recorded.
const STEPS: usize = 50;
/// The most bytes that a reader loads. A larger record counts as unreadable.
const READ_LIMIT: u64 = 256 * 1024;
/// The most command keys that one check time keeps. Later ones drop.
const COMMANDS: usize = 12;

/// One kept check time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Time {
    pub ms: u64,
    /// The check started on a busy machine (see [`crate::host_load::busy_before_check`]).
    pub busy: bool,
    /// The keys of the commands that the check ran, oldest first (see
    /// [`adlc_packs::command::running::key`]).
    pub commands: Vec<String>,
}

impl Time {
    /// A kept time: a plain number, or an object with `ms` and optional `busy` and `commands`.
    fn parse(value: &Value) -> Option<Self> {
        match value {
            Value::Object(time) => Some(Self {
                ms: time.get("ms")?.as_u64()?,
                busy: time.get("busy") == Some(&Value::Bool(true)),
                commands: time
                    .get("commands")
                    .and_then(Value::as_array)
                    .map(|keys| {
                        keys.iter()
                            .filter_map(|key| key.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
            value => Some(Self {
                ms: value.as_u64()?,
                ..Self::default()
            }),
        }
    }

    /// A plain time is a number, so an older core still reads it.
    fn to_json(&self) -> Value {
        if !self.busy && self.commands.is_empty() {
            return json!(self.ms);
        }
        let mut time = json!({"ms": self.ms});
        if self.busy {
            time["busy"] = json!(true);
        }
        if !self.commands.is_empty() {
            let keys = &self.commands[..self.commands.len().min(COMMANDS)];
            time["commands"] = json!(keys);
        }
        time
    }
}
/// The most run logs, newest first, that a new record takes its first times from.
const SEED_LOGS: usize = 20;

/// The record of the repository whose run folder is `run_dir`:
/// `<git common dir>/adlc-next/runs/<run>` gives `<git common dir>/adlc-next/check-times.json`.
fn path(run_dir: &Path) -> Option<PathBuf> {
    Some(run_dir.parent()?.parent()?.join(FILE))
}

/// The steps of the record, or `None` when it is missing, too large, not a regular file or
/// not a record of this schema.
fn read(path: &Path) -> Option<Map<String, Value>> {
    use std::io::Read;
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(READ_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > READ_LIMIT {
        return None;
    }
    let record: Value = serde_json::from_slice(&bytes).ok()?;
    if record["schema"] != SCHEMA {
        return None;
    }
    record["steps"].as_object().cloned()
}

/// The first times of a new record: the check time of the passing `done` calls in the newest
/// [`SEED_LOGS`] run logs of the repository, the newest last. A `done` passes when its accepted
/// reply opens another step or finishes the run. Its check time is the `check` phase of its line.
fn seed(common_dir: &Path) -> Map<String, Value> {
    let mut found: Vec<(u64, String, Time)> = Vec::new();
    for entries in crate::stats::newest_logs(common_dir).take(SEED_LOGS) {
        let mut current: Option<String> = None;
        for entry in &entries {
            let reply = &entry["reply"];
            if reply["ok"] != true {
                continue;
            }
            let next = reply["step"].as_str();
            let finished = reply["finished"] == true
                || reply["status"] == "finished"
                || (reply.get("step") == Some(&Value::Null) && reply["position"].is_array());
            if entry["request"]["op"] == "done"
                && let Some(step) = current.as_deref()
                && (finished || next.is_some_and(|next| next != step))
                && let (Some(ts), Some(ms)) =
                    (entry["ts"].as_u64(), entry["phases"]["check"].as_u64())
            {
                let commands = entry["commands"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|command| command["key"].as_str().map(str::to_owned))
                    .collect();
                found.push((
                    ts,
                    step.to_owned(),
                    Time {
                        ms,
                        busy: false,
                        commands,
                    },
                ));
            }
            if let Some(next) = next {
                current = Some(next.to_owned());
            }
        }
    }
    found.sort_by_key(|(ts, _, _)| *ts);
    let mut steps = Map::new();
    for (_, step, time) in found {
        if !steps.contains_key(&step) && steps.len() >= STEPS {
            continue;
        }
        if let Some(list) = steps
            .entry(step)
            .or_insert_with(|| json!([]))
            .as_array_mut()
        {
            list.push(time.to_json());
            let extra = list.len().saturating_sub(PER_STEP);
            list.drain(..extra);
        }
    }
    steps
}

/// Adds `ms`, the time of a passing check of `step`, to the record. `busy` marks a time that
/// the check took while the machine was busy (see [`crate::host_load::busy_before_check`]). A new
/// record starts with the times of earlier runs (see [`seed`]). Best effort: two runs that
/// record at the same time can lose one of the two times.
#[cfg(test)]
pub(crate) fn record(run_dir: &Path, step: &str, ms: u64, busy: bool) {
    record_time(
        run_dir,
        step,
        &Time {
            ms,
            busy,
            commands: Vec::new(),
        },
    );
}

/// Adds `time`, a passing check of `step`, to the record, as [`record`] does.
pub(crate) fn record_time(run_dir: &Path, step: &str, time: &Time) {
    let Some(path) = path(run_dir) else {
        return;
    };
    let mut steps = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => path
            .parent()
            .and_then(Path::parent)
            .map(seed)
            .unwrap_or_default(),
        // An unreadable record stays as it is: the estimate is then absent.
        _ => match read(&path) {
            Some(steps) => steps,
            None => return,
        },
    };
    if !steps.contains_key(step) && steps.len() >= STEPS {
        return;
    }
    let times = steps.entry(step).or_insert_with(|| json!([]));
    if !times.is_array() {
        *times = json!([]);
    }
    let Some(list) = times.as_array_mut() else {
        return;
    };
    list.push(time.to_json());
    let extra = list.len().saturating_sub(PER_STEP);
    list.drain(..extra);
    let record = json!({"schema": SCHEMA, "steps": steps});
    let _ = adlc_evidence::write_atomic(&path, record.to_string().as_bytes());
}

#[cfg(test)]
pub(crate) fn estimate(run_dir: &Path, step: &str, elapsed_ms: u64) -> Option<Value> {
    estimate_for(run_dir, step, elapsed_ms, &[])
}

/// The estimate for a running check of `step` that has run for `elapsed_ms` and has run or
/// runs the commands with the keys `running`: the median of the chosen recorded times of that
/// step, and the time left until it. `None` without a recorded time.
///
/// - The chosen times share the most commands with `running`. Without a shared command, all
///   times count. `sameCommands` gives the count of shared commands when it is above zero.
/// - Of those, the times of a busy machine count only when no other time is left.
pub(crate) fn estimate_for(
    run_dir: &Path,
    step: &str,
    elapsed_ms: u64,
    running: &[String],
) -> Option<Value> {
    let steps = read(&path(run_dir)?)?;
    let mut kept: Vec<(Time, usize)> = steps
        .get(step)?
        .as_array()?
        .iter()
        .filter_map(Time::parse)
        .map(|time| {
            let shared = running
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .filter(|key| time.commands.contains(key))
                .count();
            (time, shared)
        })
        .collect();
    let same = kept.iter().map(|(_, shared)| *shared).max().unwrap_or(0);
    kept.retain(|(_, shared)| *shared == same);
    let quiet = kept.iter().any(|(time, _)| !time.busy);
    let mut times: Vec<u64> = kept
        .into_iter()
        .filter(|(time, _)| !quiet || !time.busy)
        .map(|(time, _)| time.ms)
        .collect();
    if times.is_empty() {
        return None;
    }
    times.sort_unstable();
    let middle = times.len() / 2;
    // An even count takes the mean of the two middle times, rounded down.
    let ms = if times.len().is_multiple_of(2) {
        times[middle - 1] + (times[middle] - times[middle - 1]) / 2
    } else {
        times[middle]
    };
    let mut estimate = json!({
        "ms": ms,
        "leftMs": ms.saturating_sub(elapsed_ms),
        "samples": times.len(),
    });
    if same > 0 {
        estimate["sameCommands"] = json!(same);
    }
    Some(estimate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_dir(label: &str) -> (crate::testutil::Scratch, PathBuf) {
        let scratch = crate::testutil::temp_dir(&format!("check-times-{label}"));
        let dir = scratch.join("adlc-next").join("runs").join("T-1");
        std::fs::create_dir_all(&dir).unwrap();
        (scratch, dir)
    }

    #[test]
    fn the_estimate_is_the_median_of_the_last_passing_times_of_the_step() {
        // (recorded times of `build`, elapsed, expected estimate)
        for (times, elapsed, expected) in [
            (vec![], 0, Value::Null),
            (
                vec![600_000],
                0,
                json!({"ms":600_000,"leftMs":600_000,"samples":1}),
            ),
            (
                vec![600_000],
                240_000,
                json!({"ms":600_000,"leftMs":360_000,"samples":1}),
            ),
            (
                vec![600_000],
                900_000,
                json!({"ms":600_000,"leftMs":0,"samples":1}),
            ),
            (
                vec![300, 100, 200],
                0,
                json!({"ms":200,"leftMs":200,"samples":3}),
            ),
            (
                vec![100, 400],
                0,
                json!({"ms":250,"leftMs":250,"samples":2}),
            ),
            (vec![1, 2], 0, json!({"ms":1,"leftMs":1,"samples":2})),
            (
                vec![u64::MAX, u64::MAX],
                0,
                json!({"ms":u64::MAX,"leftMs":u64::MAX,"samples":2}),
            ),
            // Only the last fifteen times count.
            (
                [9_000; 3]
                    .into_iter()
                    .chain((1..=15).map(|n| n * 10))
                    .collect(),
                0,
                json!({"ms":80,"leftMs":80,"samples":15}),
            ),
        ] {
            let (_scratch, dir) = run_dir("median");
            for ms in &times {
                record(&dir, "build", *ms, false);
            }
            record(&dir, "review", 5, false);
            let got = estimate(&dir, "build", elapsed).unwrap_or(Value::Null);
            assert_eq!(got, expected, "{times:?} after {elapsed}");
            assert!(estimate(&dir, "mutation", 0).is_none());
        }
    }

    #[test]
    fn a_record_that_cannot_be_read_gives_no_estimate_and_is_left_as_it_is() {
        for (name, text) in [
            ("not json", "{".to_string()),
            (
                "other schema",
                json!({"schema":"x/1","steps":{"build":[5]}}).to_string(),
            ),
            ("too large", " ".repeat(READ_LIMIT as usize + 1)),
            (
                "no numbers",
                json!({"schema":SCHEMA,"steps":{"build":["5"]}}).to_string(),
            ),
        ] {
            let (_scratch, dir) = run_dir("bad");
            let file = path(&dir).unwrap();
            std::fs::write(&file, &text).unwrap();
            assert!(estimate(&dir, "build", 0).is_none(), "{name}");
            if name != "no numbers" {
                record(&dir, "build", 7, false);
                assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "{name}");
            }
        }
    }

    #[test]
    fn a_new_step_beyond_the_step_limit_is_not_recorded() {
        let (_scratch, dir) = run_dir("limit");
        let steps: Map<String, Value> = (0..STEPS)
            .map(|index| (format!("step-{index}"), json!([1])))
            .collect();
        let saved = json!({"schema": SCHEMA, "steps": steps});
        let file = path(&dir).unwrap();
        std::fs::write(&file, saved.to_string()).unwrap();
        record(&dir, "late", 1, false);
        assert!(estimate(&dir, "late", 0).is_none());
        assert_eq!(read(&file).unwrap().len(), STEPS);
        record(&dir, "step-0", 3, false);
        assert_eq!(estimate(&dir, "step-0", 0).unwrap()["samples"], 2);
    }
    #[test]
    fn times_of_a_busy_machine_count_only_without_other_times() {
        // (name, recorded times of `build` with their busy mark, expected median)
        for (name, times, expected) in [
            ("all quiet", vec![(100, false), (300, false)], Some(200)),
            (
                "busy ones drop out",
                vec![(100, false), (900, true), (300, false)],
                Some(200),
            ),
            ("only busy ones", vec![(900, true), (700, true)], Some(800)),
            (
                "one quiet one wins",
                vec![(900, true), (50, false)],
                Some(50),
            ),
        ] {
            let (_scratch, dir) = run_dir("busy");
            for (ms, busy) in &times {
                record(&dir, "build", *ms, *busy);
            }
            let got = estimate(&dir, "build", 0).and_then(|e| e["ms"].as_u64());
            assert_eq!(got, expected, "{name}");
        }
    }

    #[test]
    fn a_new_record_starts_with_the_passing_checks_of_earlier_logs() {
        let (_scratch, dir) = run_dir("seed");
        let line = |ts: u64, op: &str, reply: Value, check: Option<u64>| {
            let mut line = json!({"ts": ts, "request": {"op": op}, "reply": reply});
            if let Some(ms) = check {
                line["phases"] = json!({"check": ms});
            }
            line
        };
        let log = [
            line(1, "start", json!({"ok": true, "step": "build"}), None),
            // A refused check, and a mutation-like reply that keeps the step, are no pass.
            line(
                2,
                "done",
                json!({"ok": false, "refusal": {"code": "x"}}),
                Some(9),
            ),
            line(3, "done", json!({"ok": true, "step": "build"}), Some(8)),
            {
                let mut pass = line(4, "done", json!({"ok": true, "step": "review"}), Some(70));
                pass["commands"] = json!([{"id": "t", "key": "abc"}, {"id": "s"}]);
                pass
            },
            // A pass without a check time adds nothing.
            line(5, "done", json!({"ok": true, "step": "build"}), None),
            line(6, "done", json!({"ok": true, "step": "review"}), Some(90)),
            line(
                7,
                "done",
                json!({"ok": true, "step": null, "position": [3, 3]}),
                Some(40),
            ),
        ];
        let earlier = dir.parent().unwrap().join("T-0");
        std::fs::create_dir_all(&earlier).unwrap();
        let text: String = log.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(earlier.join("log.jsonl"), text).unwrap();
        // Without a record, the first estimate is absent: only a passing check writes one.
        assert!(estimate(&dir, "build", 0).is_none());
        record(&dir, "review", 10, false);
        assert_eq!(estimate(&dir, "build", 0).unwrap()["samples"], 2);
        assert_eq!(estimate(&dir, "build", 0).unwrap()["ms"], 80);
        // The keys of the log lines carry over.
        let keyed = estimate_for(&dir, "build", 0, &["abc".to_string()]).unwrap();
        assert_eq!(
            (keyed["ms"].as_u64(), keyed["sameCommands"].as_u64()),
            (Some(70), Some(1))
        );
        assert_eq!(estimate(&dir, "review", 0).unwrap()["samples"], 2);
        assert_eq!(estimate(&dir, "review", 0).unwrap()["ms"], 25);
        // A record that exists takes no more times from the logs.
        record(&dir, "review", 10, false);
        assert_eq!(estimate(&dir, "review", 0).unwrap()["samples"], 3);
    }

    #[test]
    fn the_estimate_prefers_earlier_checks_that_ran_the_same_commands() {
        let keys =
            |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
        // Earlier builds: a small test selection twice, a large one twice, one busy large one,
        // and one time from before keys.
        let kept = [
            (100, false, keys(&["fmt", "small"])),
            (120, false, keys(&["fmt", "small"])),
            (900, false, keys(&["fmt", "large"])),
            (1100, false, keys(&["fmt", "large"])),
            (5000, true, keys(&["fmt", "large"])),
            (500, false, keys(&[])),
        ];
        let (_scratch, dir) = run_dir("same");
        let times: Vec<Value> = kept
            .iter()
            .map(|(ms, busy, commands)| Time {
                ms: *ms,
                busy: *busy,
                commands: commands.clone(),
            })
            .map(|time| time.to_json())
            .collect();
        let saved = json!({"schema": SCHEMA, "steps": {"build": times}});
        std::fs::write(path(&dir).unwrap(), saved.to_string()).unwrap();
        // (name, commands of the running check, expected ms, expected sameCommands)
        for (name, running, ms, same) in [
            ("no command yet", keys(&[]), 500, None),
            ("a command no check ran", keys(&["other"]), 500, None),
            (
                "a command that all keyed checks ran",
                keys(&["fmt"]),
                510,
                Some(1),
            ),
            ("the small selection", keys(&["fmt", "small"]), 110, Some(2)),
            (
                "the large selection, busy time left out",
                keys(&["fmt", "large"]),
                1000,
                Some(2),
            ),
            (
                "a repeated key counts once",
                keys(&["small", "small"]),
                110,
                Some(1),
            ),
        ] {
            let got = estimate_for(&dir, "build", 0, &running).unwrap();
            assert_eq!(got["ms"], ms, "{name}");
            assert_eq!(got["sameCommands"].as_u64(), same, "{name}");
        }
    }
}
