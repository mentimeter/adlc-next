//! The warning of `adlc-next update` about open runs (contract §7.1, "Update ADLC:
//! `adlc-next update`"). Before it replaces the binary, update asks the new build what it does
//! with each open run of the repository, and names each run that goes back a step, each run that
//! goes on with the build that started it (contract §13, "The kept build") and each run that the
//! new build cannot carry. It asks nothing: the update goes on.
use crate::steps::{Preview, StepTable};
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Stdio};

/// What `table` does with each open run of the repository at `cwd`, as a JSON array of
/// `{run, result, step, sha256, build}`. `result` is `same`, `carry`, `back` or `refuse`.
/// `sha256` and `build` are what the run's `binary.json` records for the build that bound its
/// step table, or `null` when a field is missing or not plain. Outside a repository, or with no
/// open run, the array is empty. It reads the runs and writes nothing.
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
            json!({
                "run": run,
                "result": result,
                "step": step,
                "sha256": crate::steps::recorded_sha256(&dir),
                "build": crate::steps::recorded_build(&dir),
            })
        })
        .collect();
    runs.sort_by(|a, b| a["run"].as_str().cmp(&b["run"].as_str()));
    Value::Array(runs)
}

/// Which builds an open run may go on with after the update: the running build, which the
/// update keeps, and the builds that are already kept.
pub struct OldBuilds<'a> {
    /// The SHA-256 of the running build, read when a run needs it. The update keeps that build.
    pub running: &'a dyn Fn() -> Option<String>,
    /// Whether a kept copy of the build with this SHA-256 passes every use check.
    pub kept: &'a dyn Fn(&str) -> bool,
}

/// The warning lines for the answer `runs` of [`open_runs`]: one line for each run that goes
/// back a step, one for each run that the new build refuses but that goes on with the build that
/// started it, and one for each run that nothing carries. A run that keeps its steps gets no
/// line. An entry that is not in the expected shape gets no line either.
pub fn warning_lines(runs: &Value, old: &OldBuilds<'_>) -> Vec<String> {
    let plain = |text: &str| {
        !text.is_empty()
            && text.len() <= 100
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    };
    let mut running: Option<Option<String>> = None;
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
                "refuse" => {
                    let sha256 = entry["sha256"]
                        .as_str()
                        .filter(|sha256| crate::kept_build::is_sha256(sha256));
                    let kept = sha256.is_some_and(|sha256| {
                        let running = running.get_or_insert_with(|| (old.running)());
                        running.as_deref() == Some(sha256) || (old.kept)(sha256)
                    });
                    if kept {
                        let build = entry["build"]
                            .as_str()
                            .filter(|build| crate::steps::plain_build(build))
                            .map(|build| format!(", adlc-next {build},"))
                            .unwrap_or_default();
                        Some(format!(
                            "Open run {run} will use the old build{build} that started it, kept beside the installed binary for up to {} days: the new build cannot read the run, so ADLC passes each request of the run to the old build. The run keeps that build's guard and checks, so a later fix in the new build does not reach it.",
                            crate::kept_build::KEPT_DAYS
                        ))
                    } else {
                        Some(format!(
                            "Open run {run} cannot go on with the new build: the new build cannot prove that its passed steps keep their meaning, so it refuses `table-mismatch`. Finish the run before the update, or stop it and start a new run after it."
                        ))
                    }
                }
                _ => None,
            }
        })
        .collect()
}

/// The hidden verb that asks a build what it does with each open run.
pub const OPEN_RUNS_VERB: &str = "__open-runs";

/// Asks the new build at `binary` about the open runs of the repository in the working folder,
/// and prints a warning line for each run that goes back a step, that goes on with the old
/// build or that it refuses. A build that does not know the question, or that fails, prints
/// nothing.
///
/// `binary` is the build that update fetched or built into its own folder, and that already
/// answered `--version`. Its only argument is a fixed verb, so no text from a person or a
/// repository reaches the command. A path that is not absolute could make the system search
/// `PATH` for another program, so such a path asks nothing.
pub(crate) fn warn(binary: &Path) {
    let cwd = std::env::current_dir().ok();
    let folder = crate::kept_build::running_folder();
    let lines = warning_for(
        binary,
        cwd.as_deref(),
        &|| crate::kept_build::running_sha256().map(str::to_owned),
        folder.as_deref(),
    );
    for line in lines {
        println!("{line}");
    }
}

/// The lines that [`warn`] prints, for the new build at `binary` and the open runs of the
/// repository that holds `cwd`. `running` gives the SHA-256 of the build that update replaces, and
/// `folder` is the folder of kept builds beside it.
pub fn warning_for(
    binary: &Path,
    cwd: Option<&Path>,
    running: &dyn Fn() -> Option<String>,
    folder: Option<&Path>,
) -> Vec<String> {
    let Some(runs) = answer(binary, cwd) else {
        return Vec::new();
    };
    let kept = |sha256: &str| {
        folder.is_some_and(|folder| crate::kept_build::usable_hash(folder, sha256).is_ok())
    };
    warning_lines(
        &runs,
        &OldBuilds {
            running,
            kept: &kept,
        },
    )
}

/// What the new build at `binary` says about the open runs of the repository that holds `cwd`,
/// or `None` when it gives no answer: a path that is not absolute, a build that does not start,
/// that fails, that does not know the verb or that prints no JSON.
pub(crate) fn answer(binary: &Path, cwd: Option<&Path>) -> Option<Value> {
    if !binary.is_absolute() {
        return None;
    }
    let mut command = Command::new(binary);
    command
        .arg(OPEN_RUNS_VERB)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    // A new binary that was just written can be busy for a moment.
    let output = crate::update::retry_busy(|| command.output()).ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

/// Whether the answer of [`open_runs`] names a run that goes back a step or that the new build
/// refuses. An automatic update then waits (contract §7.1, "Automatic updates").
pub(crate) fn holds_back(runs: &Value) -> bool {
    runs.as_array()
        .into_iter()
        .flatten()
        .any(|entry| matches!(entry["result"].as_str(), Some("back" | "refuse")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_warning_names_each_run_that_goes_back_or_is_refused() {
        // The running build is all `a`; the one kept copy is all `b`.
        let (running, kept) = ("a".repeat(64), "b".repeat(64));
        let other = "c".repeat(64);
        let old = OldBuilds {
            running: &|| Some("a".repeat(64)),
            kept: &|sha256| sha256 == "b".repeat(64),
        };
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
            (
                "old build, the running one",
                json!([{"run":"R-1","result":"refuse","sha256":running,"build":"0.1.0+commit.abc"}]),
                1,
                "will use the old build, adlc-next 0.1.0+commit.abc, that started it",
            ),
            (
                "old build, a kept one",
                json!([{"run":"R-1","result":"refuse","sha256":kept,"build":null}]),
                1,
                "will use the old build that started it",
            ),
            (
                "another build, not kept",
                json!([{"run":"R-1","result":"refuse","sha256":other,"build":"0.1.0"}]),
                1,
                "cannot go on with the new build",
            ),
            (
                "no hash",
                json!([{"run":"R-1","result":"refuse","sha256":null}]),
                1,
                "cannot go on with the new build",
            ),
            (
                "odd hash",
                json!([{"run":"R-1","result":"refuse","sha256":"AB","build":"`x`"}]),
                1,
                "cannot go on with the new build",
            ),
        ];
        for (name, runs, count, words) in rows {
            let lines = warning_lines(&runs, &old);
            assert_eq!(lines.len(), count, "{name}: {lines:?}");
            if let Some(first) = lines.first() {
                assert!(first.contains(words), "{name}: {first}");
            }
        }
    }
}
