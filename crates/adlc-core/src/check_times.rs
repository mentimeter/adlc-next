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
const PER_STEP: usize = 5;
/// The most steps that the record keeps. A new step beyond this limit is not recorded.
const STEPS: usize = 50;
/// The most bytes that a reader loads. A larger record counts as unreadable.
const READ_LIMIT: u64 = 64 * 1024;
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
    let mut found: Vec<(u64, String, u64)> = Vec::new();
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
                found.push((ts, step.to_owned(), ms));
            }
            if let Some(next) = next {
                current = Some(next.to_owned());
            }
        }
    }
    found.sort_by_key(|(ts, _, _)| *ts);
    let mut steps = Map::new();
    for (_, step, ms) in found {
        if !steps.contains_key(&step) && steps.len() >= STEPS {
            continue;
        }
        if let Some(list) = steps
            .entry(step)
            .or_insert_with(|| json!([]))
            .as_array_mut()
        {
            list.push(json!(ms));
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
pub(crate) fn record(run_dir: &Path, step: &str, ms: u64, busy: bool) {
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
    list.push(if busy {
        json!({"ms": ms, "busy": true})
    } else {
        json!(ms)
    });
    let extra = list.len().saturating_sub(PER_STEP);
    list.drain(..extra);
    let record = json!({"schema": SCHEMA, "steps": steps});
    let _ = adlc_evidence::write_atomic(&path, record.to_string().as_bytes());
}

/// The estimate for a running check of `step` that has run for `elapsed_ms`: the median of the
/// recorded times of that step, and the time left until it. The times of a busy machine count
/// only when the step has no other time. `None` without a recorded time.
pub(crate) fn estimate(run_dir: &Path, step: &str, elapsed_ms: u64) -> Option<Value> {
    let steps = read(&path(run_dir)?)?;
    let kept: Vec<(u64, bool)> = steps
        .get(step)?
        .as_array()?
        .iter()
        .filter_map(|time| match time {
            Value::Object(time) if time.get("busy") == Some(&Value::Bool(true)) => {
                Some((time.get("ms")?.as_u64()?, true))
            }
            Value::Object(time) => Some((time.get("ms")?.as_u64()?, false)),
            time => Some((time.as_u64()?, false)),
        })
        .collect();
    let quiet = kept.iter().any(|(_, busy)| !busy);
    let mut times: Vec<u64> = kept
        .into_iter()
        .filter(|(_, busy)| !quiet || !busy)
        .map(|(ms, _)| ms)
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
    Some(json!({
        "ms": ms,
        "leftMs": ms.saturating_sub(elapsed_ms),
        "samples": times.len(),
    }))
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
            // Only the last five times count.
            (
                vec![9_000, 9_000, 9_000, 10, 20, 30, 40, 50],
                0,
                json!({"ms":30,"leftMs":30,"samples":5}),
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
        for index in 0..STEPS {
            record(&dir, &format!("step-{index}"), 1, false);
        }
        record(&dir, "late", 1, false);
        assert!(estimate(&dir, "late", 0).is_none());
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
            line(4, "done", json!({"ok": true, "step": "review"}), Some(70)),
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
        assert_eq!(estimate(&dir, "review", 0).unwrap()["samples"], 2);
        assert_eq!(estimate(&dir, "review", 0).unwrap()["ms"], 25);
        // A record that exists takes no more times from the logs.
        record(&dir, "review", 10, false);
        assert_eq!(estimate(&dir, "review", 0).unwrap()["samples"], 3);
    }
}
