//! The warning of `adlc-next update` about open runs (contract §7.1, "Update the core:
//! `adlc-next update`"). Before it replaces the binary, update asks the new build what it does
//! with each open run of the repository, and names each run that goes back a step or that the
//! new build cannot carry. It asks nothing: the update goes on.
use crate::steps::{Preview, StepTable};
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Stdio};

/// What `table` does with each open run of the repository at `cwd`, as a JSON array of
/// `{run, result, step}`. `result` is `same`, `carry`, `back` or `refuse`. Outside a
/// repository, or with no open run, the array is empty. It reads the runs and writes nothing.
pub fn open_runs(cwd: &Path, table: &StepTable) -> Value {
    let Ok(repo) = crate::git::discover(cwd) else {
        return json!([]);
    };
    let Ok(entries) = std::fs::read_dir(crate::state::runs_dir(&repo.common_dir)) else {
        return json!([]);
    };
    let mut runs: Vec<Value> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let run = entry.file_name().to_str()?.to_owned();
            let dir = entry.path();
            let st = crate::state::load_from_dir(&dir, &run).ok()?;
            (st.status == crate::state::RunStatus::Open).then_some((run, dir))
        })
        .map(|(run, dir)| {
            let (result, step) = match table.preview(&dir) {
                Preview::Same => ("same", None),
                Preview::Carry => ("carry", None),
                Preview::Back(step) => ("back", Some(step)),
                Preview::Refuse => ("refuse", None),
            };
            json!({"run": run, "result": result, "step": step})
        })
        .collect();
    runs.sort_by(|a, b| a["run"].as_str().cmp(&b["run"].as_str()));
    Value::Array(runs)
}

/// The warning lines for the answer `runs` of [`open_runs`]: one line for each run that goes
/// back a step or that the new build refuses. A run that keeps its steps gets no line. An
/// entry that is not in the expected shape gets no line either.
pub fn warning_lines(runs: &Value) -> Vec<String> {
    let plain = |text: &str| {
        !text.is_empty()
            && text.len() <= 100
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    };
    runs.as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let run = entry["run"].as_str().filter(|run| plain(run))?;
            match entry["result"].as_str()? {
                "back" => {
                    let step = entry["step"].as_str().filter(|step| plain(step))?;
                    Some(format!(
                        "Open run {run} goes back to step `{step}` with the new build: the checks of that step and of each later step run again. Its commits stay, and the owner is asked nothing."
                    ))
                }
                "refuse" => Some(format!(
                    "Open run {run} cannot go on with the new build: the new build cannot prove that its passed steps keep their meaning, so it refuses `table-mismatch`. Finish the run before the update, or stop it and start a new run after it."
                )),
                _ => None,
            }
        })
        .collect()
}

/// The hidden verb that asks a build what it does with each open run.
pub const OPEN_RUNS_VERB: &str = "__open-runs";

/// Asks the new build at `binary` about the open runs of the repository in the working folder,
/// and prints a warning line for each run that goes back a step or that it refuses. A build
/// that does not know the question, or that fails, prints nothing.
///
/// `binary` is the build that update fetched or built into its own folder, and that already
/// answered `--version`. Its only argument is a fixed verb, so no text from a person or a
/// repository reaches the command. A path that is not absolute could make the system search
/// `PATH` for another program, so such a path asks nothing.
pub(crate) fn warn(binary: &Path) {
    if !binary.is_absolute() {
        return;
    }
    let output = Command::new(binary)
        .arg(OPEN_RUNS_VERB)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = output else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let runs: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    for line in warning_lines(&runs) {
        println!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_warning_names_each_run_that_goes_back_or_is_refused() {
        // (name, answer, lines that name a run, the words of the first line)
        let rows = [
            ("none", json!([]), 0, ""),
            (
                "kept",
                json!([{"run":"R-1","result":"same","step":null},{"run":"R-2","result":"carry","step":null}]),
                0,
                "",
            ),
            (
                "back",
                json!([{"run":"R-1","result":"back","step":"build"}]),
                1,
                "goes back to step `build`",
            ),
            (
                "refuse",
                json!([{"run":"R-1","result":"refuse","step":null}]),
                1,
                "cannot go on with the new build",
            ),
            (
                "odd names",
                json!([{"run":"R 1","result":"refuse"},{"run":"R-2","result":"back","step":"`x`"}]),
                0,
                "",
            ),
            ("not an array", json!({"run":"R-1"}), 0, ""),
        ];
        for (name, runs, count, words) in rows {
            let lines = warning_lines(&runs);
            assert_eq!(lines.len(), count, "{name}: {lines:?}");
            if let Some(first) = lines.first() {
                assert!(first.contains(words), "{name}: {first}");
            }
        }
    }
}
