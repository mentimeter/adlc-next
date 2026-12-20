//! The test run of the last passing build, which the mutation step may use as its classic
//! baseline (contract, "Mutation: the build's test run as the classic baseline").
//!
//! Build keeps each test command that passed at its first try, with its time and the names of
//! its passed tests. Mutation uses a kept run only when every input is the same: the binary,
//! the run base, the changed files with their bytes and modes, the command, and the
//! failed-test line that named the passed tests. Anything else runs the baseline again.
use super::*;
use std::collections::BTreeSet;

/// The run-folder file of the kept test runs.
const FILE: &str = "build-baseline.json";
/// The schema of that file. A file with another schema is never read.
const SCHEMA: &str = "adlc.build-baseline/1";

/// One test command of build that passed at its first try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Run {
    pub command: String,
    pub took: Duration,
    /// The names of the passed tests, read with `stop`. `None` when the run named none or
    /// the command has no failed-test line.
    pub passed: Option<Vec<String>>,
    pub stop: Option<manifest::StopAt>,
}

/// The digest of the tree that build's test commands ran on: the change snapshot against the
/// run base, and the mode of each changed path.
pub(crate) fn tree(top: &Path, snapshot: &Value) -> String {
    let mut hash = Sha256::new();
    switched::digest_part(&mut hash, snapshot.to_string().as_bytes());
    for path in snapshot["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| file["path"].as_str())
    {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                fs::symlink_metadata(top.join(path)).map_or(0, |meta| meta.permissions().mode());
            switched::digest_part(&mut hash, &mode.to_le_bytes());
        }
        #[cfg(not(unix))]
        let _ = (top, path);
    }
    adlc_evidence::lower_hex(&hash.finalize())
}

fn stop_json(stop: Option<&manifest::StopAt>) -> Value {
    stop.map_or(
        Value::Null,
        |stop| json!({"prefix": stop.prefix, "suffix": stop.suffix, "passed": stop.passed}),
    )
}

/// Forgets the runs of the last build. Every build check starts here.
pub(crate) fn clear(run_dir: &Path) {
    let _ = fs::remove_file(run_dir.join(FILE));
}

/// Keeps the passing first runs of a passing build. `snapshot` is the change snapshot that
/// the test commands started on, and the caller checks that they left it as it was. A failed
/// write keeps nothing, so mutation runs its own baseline.
pub(crate) fn save(top: &Path, run_dir: &Path, base: &str, snapshot: &Value, runs: &[Run]) {
    if runs.is_empty() {
        return;
    }
    let runs = runs
        .iter()
        .map(|run| {
            json!({
                "command": run.command,
                "baselineMs": u64::try_from(run.took.as_millis()).unwrap_or(u64::MAX),
                "passedTests": run.passed,
                "stopAt": stop_json(run.stop.as_ref()),
            })
        })
        .collect::<Vec<_>>();
    let record = json!({
        "schema": SCHEMA,
        "binaryVersion": crate::binary_version(),
        "base": base,
        "tree": tree(top, snapshot),
        "runs": runs,
    });
    let path = run_dir.join(FILE);
    if adlc_evidence::write_atomic(&path, format!("{record}\n").as_bytes()).is_err() {
        let _ = fs::remove_file(&path);
    }
}

/// The kept run of `command` when every input is the same. Its passed tests count only when
/// they were read with the same failed-test line as `stop`. A file that cannot be read, is
/// not a regular file, has another schema or other inputs gives nothing.
pub(crate) fn load(
    top: &Path,
    run_dir: &Path,
    base: &str,
    snapshot: &Value,
    command: &str,
    stop: Option<&manifest::StopAt>,
) -> Option<Baseline> {
    let path = run_dir.join(FILE);
    if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return None;
    }
    let record = serde_json::from_slice::<Value>(&fs::read(&path).ok()?).ok()?;
    if record["schema"] != SCHEMA
        || record["binaryVersion"] != crate::binary_version()
        || record["base"] != base
        || record["tree"] != tree(top, snapshot).as_str()
    {
        return None;
    }
    let run = record["runs"]
        .as_array()?
        .iter()
        .find(|run| run["command"] == command)?;
    let took = Duration::from_millis(run["baselineMs"].as_u64()?);
    let passed = match &run["passedTests"] {
        Value::Null => None,
        names => Some(serde_json::from_value::<Vec<String>>(names.clone()).ok()?),
    };
    // Names read with another failed-test line cannot stop a mutant early.
    let passed = passed.filter(|names| !names.is_empty() && run["stopAt"] == stop_json(stop));
    Some(Baseline { took, passed })
}

/// As [`load`], for a chain of selected commands too: a chain is kept when build kept each of
/// its commands, and its time is their sum. Its passed tests are those of every command, and
/// only when each command kept its own.
pub(crate) fn load_command(
    top: &Path,
    run_dir: &Path,
    base: &str,
    snapshot: &Value,
    command: &str,
    stop: Option<&manifest::StopAt>,
) -> Option<Baseline> {
    let Some(parts) = crate::command::chain_parts(command) else {
        return load(top, run_dir, base, snapshot, command, stop);
    };
    let mut took = Duration::ZERO;
    let mut passed = Some(BTreeSet::new());
    for part in &parts {
        let run = load(top, run_dir, base, snapshot, part, stop)?;
        took += run.took;
        passed = passed.zip(run.passed).map(|(mut all, names)| {
            all.extend(names);
            all
        });
    }
    Some(Baseline {
        took,
        passed: passed.map(|names| names.into_iter().collect()),
    })
}
