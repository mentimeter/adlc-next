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

/// Adds `ms`, the time of a passing check of `step`, to the record. Best effort: two runs that
/// record at the same time can lose one of the two times.
pub(crate) fn record(run_dir: &Path, step: &str, ms: u64) {
    let Some(path) = path(run_dir) else {
        return;
    };
    let mut steps = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Map::new(),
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
    list.push(json!(ms));
    let extra = list.len().saturating_sub(PER_STEP);
    list.drain(..extra);
    let record = json!({"schema": SCHEMA, "steps": steps});
    let _ = adlc_evidence::write_atomic(&path, record.to_string().as_bytes());
}

/// The estimate for a running check of `step` that has run for `elapsed_ms`: the median of the
/// recorded times of that step, and the time left until it. `None` without a recorded time.
pub(crate) fn estimate(run_dir: &Path, step: &str, elapsed_ms: u64) -> Option<Value> {
    let steps = read(&path(run_dir)?)?;
    let mut times: Vec<u64> = steps
        .get(step)?
        .as_array()?
        .iter()
        .filter_map(Value::as_u64)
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
                record(&dir, "build", *ms);
            }
            record(&dir, "review", 5);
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
                record(&dir, "build", 7);
                assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "{name}");
            }
        }
    }

    #[test]
    fn a_new_step_beyond_the_step_limit_is_not_recorded() {
        let (_scratch, dir) = run_dir("limit");
        for index in 0..STEPS {
            record(&dir, &format!("step-{index}"), 1);
        }
        record(&dir, "late", 1);
        assert!(estimate(&dir, "late", 0).is_none());
        record(&dir, "step-0", 3);
        assert_eq!(estimate(&dir, "step-0", 0).unwrap()["samples"], 2);
    }
}
