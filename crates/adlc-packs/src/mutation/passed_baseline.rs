//! The classic baseline that passed in a call before the call saved its result (contract,
//! "Mutation: the per-mutant limit and the cache"). A later call of the same key reuses it,
//! so a call that stops before its first save of `result.json` does not cost the baseline
//! again.
use super::*;

/// The file in the mutation state folder.
const FILE: &str = "passed-baseline.json";
/// The schema of that file. A file with another schema is never read.
const SCHEMA: &str = "adlc.passed-baseline/1";

/// Saves the passed classic baseline of `key`. A call whose record cannot be saved goes on,
/// and a later call runs the baseline again.
pub(crate) fn save(state: &Path, key: &str, baseline: &Baseline) {
    let record = json!({
        "schema": SCHEMA,
        "key": key,
        "baselineMs": u64::try_from(baseline.took.as_millis()).unwrap_or(u64::MAX),
        "passedTests": baseline.passed,
    });
    let _ = fs::create_dir_all(state).and_then(|()| {
        adlc_evidence::write_atomic(&state.join(FILE), format!("{record}\n").as_bytes())
    });
}

/// The passed classic baseline of `key`. A file that cannot be read, has another schema or
/// another key, or lacks a part gives nothing. The key holds the tree, the command, the
/// binary and the pack assets, so a reused baseline ran on the same inputs.
pub(crate) fn load(state: &Path, key: &str) -> Option<Baseline> {
    let record: Value = serde_json::from_slice(&fs::read(state.join(FILE)).ok()?).ok()?;
    if record["schema"] != SCHEMA || record["key"] != key {
        return None;
    }
    let passed = match &record["passedTests"] {
        Value::Null => None,
        names => Some(serde_json::from_value::<Vec<String>>(names.clone()).ok()?),
    };
    Some(Baseline {
        took: Duration::from_millis(record["baselineMs"].as_u64()?),
        passed,
    })
}
