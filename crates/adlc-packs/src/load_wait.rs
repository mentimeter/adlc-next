//! A long test command waits for a loaded machine before it starts (contract §7.2, "A long
//! test command on a loaded machine").
//!
//! Other runs of the repository, or other programs, can load the machine. A test command that
//! needs minutes then runs slower and can stop at the step limit with no failed test. So
//! before a test command whose recorded time is long, ADLC reads the load for each CPU. While
//! it is high, ADLC waits a short, fixed time at most, and counts the wait as machine wait, not
//! as test time. When the load stays high, the command starts anyway and ADLC keeps the load,
//! so a timeout refusal can name it.

use crate::command::{running, slots};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

/// A command whose recorded time is at least this long waits for a loaded machine.
pub const LONG_MS: u64 = 120_000;
/// The load for each CPU from which the machine counts as loaded.
pub const BUSY_LOAD_PER_CPU: f64 = 2.0;
/// How long ADLC waits before it reads the load again.
pub const POLL: Duration = Duration::from_secs(15);
/// The most time that ADLC waits for the load to drop.
pub const MAX_WAIT: Duration = Duration::from_secs(120);

/// The load for each CPU now, or `None` when it is unknown.
fn read() -> Option<f64> {
    // A test with a manual clock must not wait for the load of the machine that runs it.
    if adlc_base::clock::current().is_some() {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/loadavg").ok()?;
        let load: f64 = text.split_whitespace().next()?.parse().ok()?;
        let ratio = load / crate::config::cores() as f64;
        return ratio.is_finite().then_some(ratio);
    }
    #[allow(unreachable_code)]
    None
}

fn busy(load: Option<f64>) -> bool {
    load.is_some_and(|load| load >= BUSY_LOAD_PER_CPU)
}

/// What the wait before a command found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Outcome {
    /// How long ADLC waited.
    pub waited: Duration,
    /// The load for each CPU when the wait ended. `None` when the command is not long, or the
    /// load is unknown.
    pub load: Option<f64>,
}

/// Waits while the load stays high, for a command whose recorded time is `recorded_ms`. `load`
/// reads the load for each CPU and `sleep` waits for one [`POLL`].
pub(crate) fn wait_with(
    recorded_ms: u64,
    mut load: impl FnMut() -> Option<f64>,
    mut sleep: impl FnMut(Duration),
) -> Outcome {
    let mut outcome = Outcome {
        waited: Duration::ZERO,
        load: None,
    };
    if recorded_ms < LONG_MS {
        return outcome;
    }
    outcome.load = load();
    while busy(outcome.load) && outcome.waited < MAX_WAIT {
        sleep(POLL);
        outcome.waited += POLL;
        outcome.load = load();
    }
    outcome
}

/// The load of the commands that started on a loaded machine: run folder, command and load.
static STARTED: Mutex<Vec<(PathBuf, String, f64)>> = Mutex::new(Vec::new());

fn remember(run_dir: &Path, command: &str, load: Option<f64>) {
    let mut started = STARTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    started.retain(|(dir, known, _)| dir != run_dir || known != command);
    if let Some(load) = load.filter(|load| busy(Some(*load))) {
        started.push((run_dir.to_path_buf(), command.to_owned(), load));
    }
}

/// Before a test command of this run starts: waits while the machine is loaded, when the
/// command's recorded time is long. The first run of a command has no record and starts at
/// once.
pub(crate) fn before(run_dir: &Path, command: &str) {
    let Some((recorded_ms, _)) = running::earlier(run_dir, command) else {
        return;
    };
    let outcome = wait_with(recorded_ms, read, |step| {
        adlc_base::clock::wait_until(adlc_base::clock::now() + step);
        slots::note_wait(step);
    });
    if outcome.waited > Duration::ZERO {
        crate::trace::cause("machine-load-wait");
    }
    remember(run_dir, command, outcome.load);
}

/// The sentence for a timeout refusal of `command`: the load when it started, when it started
/// on a loaded machine.
pub(crate) fn timeout_note(run_dir: &Path, command: &str) -> Option<String> {
    let started = STARTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_, _, load) = started
        .iter()
        .find(|(dir, known, _)| dir == run_dir && known == command)?;
    Some(format!(
        "The machine was under heavy load when this command started: {load:.1} for each CPU. The load is the likely cause of the stop."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each row: name, the recorded time of the command in seconds, the loads that the reader
    /// gives in turn (the last one repeats), the waits, and the load at the start.
    #[test]
    fn a_long_command_waits_for_a_loaded_machine_and_a_timeout_names_the_load() {
        type Row<'a> = (&'a str, u64, &'a [f64], usize, Option<f64>);
        let rows: [Row; 5] = [
            (
                "high load, long command",
                600,
                &[3.9, 3.9, 0.5],
                2,
                Some(0.5),
            ),
            ("high load, short command", 20, &[3.9], 0, None),
            ("a quiet machine", 600, &[0.5], 0, Some(0.5)),
            ("the load stays high", 600, &[3.9], 8, Some(3.9)),
            ("no record of a time", 0, &[3.9], 0, None),
        ];
        for (name, seconds, loads, waits, load) in rows {
            let mut reads = 0;
            let mut slept = 0;
            let outcome = wait_with(
                seconds * 1000,
                || {
                    let value = loads[reads.min(loads.len() - 1)];
                    reads += 1;
                    Some(value)
                },
                |step| {
                    assert_eq!(step, POLL, "{name}");
                    slept += 1;
                },
            );
            assert_eq!(slept, waits, "{name}: waits");
            assert_eq!(outcome.waited, POLL * waits as u32, "{name}: waited");
            assert_eq!(outcome.load, load, "{name}: load");
        }
        // A command that started on a loaded machine and timed out names the load. A command
        // that started on a quiet machine does not.
        let dir = PathBuf::from("run-load-note");
        remember(&dir, "slow", Some(3.94));
        remember(&dir, "quiet", Some(0.5));
        let note = timeout_note(&dir, "slow").expect("a note for a loaded start");
        assert!(note.contains("3.9 for each CPU"), "{note}");
        assert_eq!(timeout_note(&dir, "quiet"), None);
        assert_eq!(timeout_note(&dir, "other"), None);
        remember(&dir, "slow", Some(0.4));
        assert_eq!(
            timeout_note(&dir, "slow"),
            None,
            "a later start replaces it"
        );
    }
}
